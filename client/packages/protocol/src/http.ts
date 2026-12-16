import createClient, { type Client } from "openapi-fetch";
import {
  decodeChallenge,
  DEVICE_HEADER,
  type DeviceCredentialStore,
  DevicePuzzleRefusedError,
  MAX_PUZZLE_BITS,
  MemoryDeviceCredentialStore,
  PUZZLE_TIME_LIMIT_MS,
  type PuzzleSolver,
  RENEWAL_HEADER,
  solvePuzzle,
} from "./device";
import { serverDelayMs } from "./events";
import { acceptLanguage } from "./languages";
import type { components, paths } from "./generated/openapi";
import {
  handoffPageUrl,
  pkcePair,
  PasskeyCancelledError,
  PasskeyUnavailableError,
  rpIdFits,
  rpIdOf,
  runInPage,
  signalUnknownCredential,
  type Passkey,
  type PasskeyPurpose,
  type PasskeyTransport,
} from "./passkeys";
import {
  ApiProblemError,
  UnreachableError,
  isProblem,
  transportProblem,
  type Problem,
} from "./problem";
import { ServerClock, type ClockOffsetStore } from "./serverClock";
import {
  type Session,
  type SessionStore,
  type UnrecordedSession,
  sessionIsFrom,
  sessionTokenExpiresSoon,
} from "./session";
import { API_PREFIX, requireSecure } from "./urls";
import type {
  IdentityProviderOutcome,
  IdentityProviderPurpose,
  PendingAccount,
} from "./identityProviders";
import type { PasskeyHandoff } from "./passkeys";

export type Paths = paths;

/**
 * How earning a device credential ended: earned; refused, the puzzle being one this client won't
 * solve; or failed, with the answer to the step that failed, unread, which callers are given in
 * place of the refusal that sent them to earn one.
 */
type Earning = "earned" | DevicePuzzleRefusedError | { failed: Response };
export type Schemas = components["schemas"];

/** The openapi-fetch client for the Aspen REST API. Every call is typed by path and method. */
export type AspenHttpClient = Client<paths>;

export interface AspenClientOptions {
  /** Server origin, e.g. `https://chat.example.org`. Paths already include `/api/v1`. */
  baseUrl: string;
  /**
   * Where the session is kept. The client gives a kept session only to the deployment it records
   * having issued it (`sessionIsFrom`), and forgets one issued by any other.
   */
  sessionStore: SessionStore;
  /**
   * What becomes of a kept session that records no deployment (`UnrecordedSession`). Defaults to
   * `adopt`, which records `baseUrl` in it.
   */
  unrecordedSession?: UnrecordedSession;
  /** Override for tests and non-browser shells. Defaults to the global `fetch`. */
  fetch?: typeof globalThis.fetch;
  /**
   * Refresh the session token when it expires within this many milliseconds rather than waiting
   * for a 401. Defaults to one minute.
   */
  refreshLeewayMs?: number;
  /** Called after a login, refresh, or logout changes the stored session. */
  onSessionChange?: (session: Session | null) => void;
  /** Waits the given milliseconds; tests replace it. */
  sleep?: (ms: number) => Promise<void>;
  /** Reads the device's clock, as milliseconds since the epoch; tests replace it. */
  now?: () => number;
  /** Where this server's device credential is kept (`device.ts`). Defaults to memory. */
  deviceStore?: DeviceCredentialStore;
  /**
   * Where this server's clock offset is kept between runs (`serverClock.ts`), so the clock is
   * corrected before the event stream's first `ready`. Without one it starts from zero.
   */
  clockStore?: ClockOffsetStore;
  /**
   * Solves the puzzle a device credential is earned with. Defaults to `solvePuzzle`, on the
   * calling thread; a page passes one that runs in a worker.
   */
  solvePuzzle?: PuzzleSolver;
}

/**
 * A read the server refuses for going too fast is tried once more after the `Retry-After` it
 * gives, if that is at most this long; a longer wait, or a refused write, is the caller's.
 */
export const RATE_LIMIT_RETRY_MAX_MS = 5_000;

/** The methods a plugin's view may call its routes with. */
const PLUGIN_ROUTE_METHODS = new Set(["GET", "POST", "PUT", "PATCH", "DELETE"]);

export type SessionListener = (session: Session | null) => void;

export type SecondFactorMethod = Schemas["SecondFactorMethod"];
export type TypedSecondFactor = Schemas["TypedSecondFactor"];
export type ReauthenticationMethod = Schemas["ReauthenticationMethod"];
export type AuthMethods = Schemas["AuthMethods"];
export type DeploymentProfile = Schemas["DeploymentProfile"];
export type Limits = Schemas["Limits"];
export type PublishedDocument = Schemas["PublishedDocument"];
export type DocumentKind = Schemas["DocumentKind"];
export type DeviceLink = Schemas["DeviceLink"];
export type DeviceLinkScan = Schemas["DeviceLinkScan"];
export type DeviceLinkProgress = Schemas["DeviceLinkProgress"];
export type DeviceLinkAccount = Schemas["DeviceLinkAccount"];
export type RegistrationInviteRead = Schemas["Sideloaded_RegistrationInvitePreview"];

/** Where a sign-in code stands, for the device it signs in. A `signedIn` session is stored. */
export type DeviceLinkClaim =
  | { status: "waiting" }
  | { status: "scanned"; deviceName: string }
  /** The signed-in device typed the code: claim again naming this account once it is confirmed. */
  | { status: "confirmAccount"; account: DeviceLinkAccount }
  | { status: "signedIn"; session: Session };

/** How a password sign-in ended. */
export type LoginOutcome =
  | { status: "signedIn"; session: Session }
  | { status: "secondFactorRequired"; ticket: string; methods: SecondFactorMethod[] };

/**
 * How long before its ceremony expires a conditional sign-in stops offering passkeys, so that a
 * pick never reaches the server after it.
 */
const CONDITIONAL_EXPIRY_MARGIN_MS = 15_000;

/** What a passkey ceremony asks for. */
export interface PasskeyRequest {
  purpose: PasskeyPurpose;
  /** `signIn` as the second factor of a password sign-in: the ticket it left waiting. */
  ticket?: string;
  /** `register`: what to call the passkey. */
  name?: string;
}

/** How a passkey ceremony ended. A `signedIn` session is already stored. */
export type PasskeyOutcome =
  | { outcome: "signedIn"; session: Session }
  | { outcome: "passkeyAdded"; passkey: Passkey; recoveryCodes: string[] | null }
  | { outcome: "reauthenticated"; verifiedUntil: string };

/**
 * Everything a shell needs to talk to one Aspen server: a typed REST client whose requests
 * carry the session token and transparently refresh it, and the session lifecycle around it.
 *
 * Auth handling lives in a `fetch` wrapper rather than openapi-fetch middleware so a request
 * can be retried after a refresh without re-serialising its body.
 */
export class AspenClient {
  readonly api: AspenHttpClient;
  readonly baseUrl: string;
  /**
   * This server's clock, which every time it stamped is judged against. `AspenSync` sets it by
   * each `ready` of the event stream; until one arrives it stands where the last run left it
   * (`clockStore`), or is the device's own.
   */
  readonly clock: ServerClock;

  readonly #store: SessionStore;
  /** The origin of `baseUrl`, which every session this client keeps records. */
  readonly #origin: string;
  readonly #fetch: typeof globalThis.fetch;
  readonly #refreshLeewayMs: number;
  readonly #onSessionChange: SessionListener | undefined;
  readonly #sleep: (ms: number) => Promise<void>;
  readonly #listeners = new Set<SessionListener>();
  /**
   * The session as last read from or written to the store. Cached so `session` returns the same
   * object until it changes, which lets React's `useSyncExternalStore` compare snapshots by
   * identity.
   */
  #session: Session | null;
  /** In-flight refresh, shared so concurrent 401s trigger one refresh instead of a stampede. */
  #refreshing: Promise<boolean> | null = null;
  readonly #deviceStore: DeviceCredentialStore;
  readonly #solvePuzzle: PuzzleSolver;
  /** The read of the deployment's profile in flight, which concurrent callers share. */
  #profileRead: Promise<DeploymentProfile> | null = null;
  /** The deployment's limits as its profile last gave them. */
  #limits: Limits | null = null;
  /** Earning a device credential, shared so concurrent refusals solve one puzzle. */
  #earning: Promise<Earning> | null = null;

  /** Throws `InsecureAddressError` for a deployment not reached over HTTPS (`requireSecure`). */
  constructor(options: AspenClientOptions) {
    this.baseUrl = requireSecure(options.baseUrl);
    this.#store = options.sessionStore;
    const given = options.fetch ?? ((input, init) => globalThis.fetch(input, init));
    // A request that gets no answer rejects as `UnreachableError`; one stopped by its signal
    // stays the `AbortError` it was.
    const fetch: typeof globalThis.fetch = (input, init) =>
      given(input, init).catch((error: unknown) => {
        throw error instanceof DOMException && error.name === "AbortError"
          ? error
          : new UnreachableError(this.baseUrl, { cause: error });
      });
    this.#fetch = (input, init) => {
      const languages = acceptLanguage();
      if (languages === null) {
        return fetch(input, init);
      }
      // Set in place: rebuilding a request would have to copy a body that is a stream.
      if (input instanceof Request) {
        input.headers.set("accept-language", languages);
        return fetch(input, init);
      }
      const headers = new Headers(init?.headers);
      headers.set("accept-language", languages);
      return fetch(input, { ...init, headers });
    };
    this.#refreshLeewayMs = options.refreshLeewayMs ?? 60_000;
    this.clock = new ServerClock(options.now, options.clockStore);
    this.#onSessionChange = options.onSessionChange;
    this.#sleep =
      options.sleep ?? ((ms) => new Promise((resolve) => globalThis.setTimeout(resolve, ms)));
    this.#origin = new URL(this.baseUrl).origin;
    this.#session = this.#kept(options.unrecordedSession ?? "adopt");
    this.#deviceStore = options.deviceStore ?? new MemoryDeviceCredentialStore();
    this.#solvePuzzle = options.solvePuzzle ?? solvePuzzle;
    this.api = createClient<paths>({
      baseUrl: this.baseUrl,
      fetch: (request) => this.#authenticatedFetch(request),
      // The server declares array query parameters such as `include` with OpenAPI's
      // `style: form, explode: false`, so they travel as one comma-separated value.
      querySerializer: { array: { style: "form", explode: false } },
    });
  }

  get session(): Session | null {
    return this.#session;
  }

  /**
   * Registers for session changes and returns the unsubscribe function. Shaped for React's
   * `useSyncExternalStore(client.subscribe, () => client.session)`.
   */
  readonly subscribe = (listener: SessionListener): (() => void) => {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  };

  get isLoggedIn(): boolean {
    return this.session !== null;
  }

  /**
   * Signs in with a password. An account with two-factor sign-in on is not signed in yet: the
   * outcome carries the ticket to finish with `completeSecondFactor` or a passkey. Throws
   * `ApiProblemError` on failure.
   */
  async login(username: string, password: string): Promise<LoginOutcome> {
    const { data, error, response } = await this.api.POST(`${API_PREFIX}/auth/login`, {
      body: { username, password },
    });
    if (data === undefined) {
      throw new ApiProblemError(problemOf(error, response));
    }
    if (data.status === "secondFactorRequired") {
      return { status: "secondFactorRequired", ticket: data.ticket, methods: data.methods };
    }
    return { status: "signedIn", session: this.#adopt(data) };
  }

  /** Finishes a password sign-in with an authenticator code or a recovery code. */
  async completeSecondFactor(
    ticket: string,
    method: TypedSecondFactor,
    code: string,
  ): Promise<Session> {
    const response = await this.api.POST(`${API_PREFIX}/auth/login/second-factor`, {
      body: { ticket, method, code },
    });
    return this.#adopt(unwrap(response));
  }

  /** How this server lets people sign in: whether it offers passkeys, and on which domain. */
  async authMethods(): Promise<AuthMethods> {
    return unwrap(await this.api.GET(`${API_PREFIX}/auth/methods`));
  }

  /**
   * How the deployment presents itself: its display name and icon. Needs no session. Calls made
   * while one is in flight share its answer.
   */
  deploymentProfile(): Promise<DeploymentProfile> {
    this.#profileRead ??= this.api
      .GET(`${API_PREFIX}/deployment`)
      .then(unwrap)
      .then((profile) => {
        this.#limits = profile.limits;
        return profile;
      })
      .finally(() => {
        this.#profileRead = null;
      });
    return this.#profileRead;
  }

  /**
   * The limits on what the deployment's requests may carry, as its profile last gave them;
   * `null` before any read of it has answered. Each deployment holds its own, as its version
   * has them.
   */
  get knownLimits(): Limits | null {
    return this.#limits;
  }

  /** The deployment's limits: those last read, or its profile's, read now when none were. */
  async limits(): Promise<Limits> {
    return this.#limits ?? (await this.deploymentProfile()).limits;
  }

  /**
   * The deployment's Privacy Policy or Terms of Use, with `body` `null` where it has published
   * none. Needs no session.
   */
  async deploymentDocument(kind: DocumentKind): Promise<PublishedDocument> {
    return unwrap(
      await this.api.GET(`${API_PREFIX}/deployment/documents/{document}`, {
        params: { path: { document: kind } },
      }),
    );
  }

  /**
   * A usable registration invite, with the community a dual invite joins sideloaded. Needs no
   * session. Throws `ApiProblemError` (`notFound`) for one that is unknown or no longer works.
   */
  async registrationInvite(code: string): Promise<RegistrationInviteRead> {
    return unwrap(
      await this.api.GET(`${API_PREFIX}/registration-invites/{code}`, {
        params: { path: { code }, query: { include: ["community"] } },
      }),
    );
  }

  /**
   * Starts a sign-in code (`/auth/device-links`), with a user code (`link.code`) to type where
   * the QR code cannot be scanned. Signed in, it offers this account to a device that takes it;
   * signed out, it asks a signed-in device for a sign-in, naming this device `deviceName`, and
   * `verifier` is what to claim it with (`claimDeviceLink`).
   */
  async startDeviceLink(
    deviceName?: string,
  ): Promise<{ link: DeviceLink; verifier: string | null }> {
    if (this.session !== null) {
      return {
        link: unwrap(
          await this.api.POST(`${API_PREFIX}/auth/device-links`, { body: { withCode: true } }),
        ),
        verifier: null,
      };
    }
    const { verifier, challenge } = await pkcePair();
    const link = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/device-links`, {
        body: {
          codeChallenge: challenge,
          withCode: true,
          ...(deviceName === undefined ? {} : { deviceName }),
        },
      }),
    );
    return { link, verifier };
  }

  /**
   * Scans a sign-in code. Signed in, it grants a device asking for a sign-in (confirm with
   * `approveDeviceLink`); signed out, it asks to be signed in, naming this device `deviceName`,
   * and `verifier` is what to claim with.
   */
  async scanDeviceLink(
    id: string,
    deviceName: string,
  ): Promise<{ scan: DeviceLinkScan; verifier: string | null }> {
    if (this.session !== null) {
      const scan = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/device-links/{link}/scan`, {
          params: { path: { link: id } },
          body: {},
        }),
      );
      return { scan, verifier: null };
    }
    const { verifier, challenge } = await pkcePair();
    const scan = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/device-links/{link}/scan`, {
        params: { path: { link: id } },
        body: { deviceName, codeChallenge: challenge },
      }),
    );
    return { scan, verifier };
  }

  /**
   * Takes a sign-in code by typing the user code another device shows, as scanning its QR code
   * would, and returns the link's id with what a scan returns. Signed in, the code must be one
   * asking for a sign-in; signed out, one offering an account, and this device is named
   * `deviceName`. Throws `ApiProblemError` (`deviceLinkCodeUnknown`) for a code that matches
   * nothing waiting for this device.
   */
  async enterDeviceLinkCode(
    code: string,
    deviceName: string,
  ): Promise<{ id: string; scan: DeviceLinkScan; verifier: string | null }> {
    if (this.session !== null) {
      const { id, ...scan } = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/device-link-entries`, { body: { code } }),
      );
      return { id, scan, verifier: null };
    }
    const { verifier, challenge } = await pkcePair();
    const { id, ...scan } = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/device-link-entries`, {
        body: { code, deviceName, codeChallenge: challenge },
      }),
    );
    return { id, scan, verifier };
  }

  /** Where a sign-in code this signed-in device shows stands. */
  async deviceLinkProgress(id: string): Promise<DeviceLinkProgress> {
    return unwrap(
      await this.api.GET(`${API_PREFIX}/auth/device-links/{link}`, {
        params: { path: { link: id } },
      }),
    );
  }

  /** Confirms the device a sign-in code is for, signing it in to this account. */
  async approveDeviceLink(id: string): Promise<void> {
    const result = await this.api.PUT(`${API_PREFIX}/auth/device-links/{link}/approval`, {
      params: { path: { link: id } },
    });
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /** Ends a sign-in code before it signs anyone in: declining it, or giving up on it. */
  async cancelDeviceLink(id: string): Promise<void> {
    const result = await this.api.DELETE(`${API_PREFIX}/auth/device-links/{link}`, {
      params: { path: { link: id } },
    });
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /**
   * Asks for the sign-in a code promises this device, with the verifier it was started or
   * scanned with; once the other device confirms, the session is stored. `account` is the
   * account this device's person confirmed after a `confirmAccount` answer.
   */
  async claimDeviceLink(id: string, verifier: string, account?: string): Promise<DeviceLinkClaim> {
    const claimed = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/device-links/{link}/claim`, {
        params: { path: { link: id } },
        body: { codeVerifier: verifier, ...(account === undefined ? {} : { account }) },
      }),
    );
    switch (claimed.status) {
      case "signedIn":
        return { status: "signedIn", session: this.#adopt(claimed) };
      case "scanned":
        return { status: "scanned", deviceName: claimed.deviceName };
      case "confirmAccount":
        return { status: "confirmAccount", account: claimed };
      case "waiting":
        return { status: "waiting" };
    }
  }

  /**
   * Proves again who the user is, so the session may change security settings for a while.
   * Returns until when.
   */
  async reauthenticate(method: ReauthenticationMethod, secret: string): Promise<string> {
    const response = await this.api.POST(`${API_PREFIX}/auth/reauthenticate`, {
      body: { method, secret },
    });
    return unwrap(response).verifiedUntil;
  }

  /**
   * Runs a passkey ceremony end to end: in this page, or handed to the server's page in the
   * system browser. Throws `PasskeyCancelledError` when the user backs out, and
   * `ApiProblemError` when the server refuses.
   */
  async runPasskeyCeremony(
    request: PasskeyRequest,
    transport: PasskeyTransport,
  ): Promise<PasskeyOutcome> {
    if (transport.kind === "inPage") {
      const started = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies`, { body: request }),
      );
      const credential = await runInPage(started.purpose, started.options);
      return this.#completeInPage(transport.rpId, started.id, credential);
    }
    if (transport.kind === "native") {
      // Run like one in this page: started and completed by this sign-in, so it stays bound
      // to it. A ceremony the platform cannot run is left to expire, and another goes to the
      // system browser.
      const started = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies`, { body: request }),
      );
      const publicKey = (started.options as { publicKey?: unknown }).publicKey;
      // Credential Manager checks only that the relying party's own domain names this app,
      // and the app's origin is the same for every deployment, so options another
      // deployment's ceremony gave would be signed for it here. A browser holds a page to its
      // own domain; this holds the deployment to its own, and anything else goes to the
      // system browser, which opens this deployment's page.
      const host = new URL(this.baseUrl).hostname;
      const rpId = rpIdOf(started.purpose, publicKey);
      let credential: Record<string, unknown>;
      try {
        if (rpId === null || !rpIdFits(rpId, host)) {
          throw new PasskeyUnavailableError(`relying party ${rpId ?? "(none)"} is not ${host}'s`);
        }
        credential =
          started.purpose === "register"
            ? await transport.native.create(publicKey, host)
            : await transport.native.get(publicKey, host);
      } catch (e) {
        if (e instanceof PasskeyUnavailableError) {
          return this.runPasskeyCeremony(request, {
            kind: "handoff",
            handoff: transport.fallback,
          });
        }
        throw e;
      }
      return this.#passkeyOutcome(
        unwrap(
          await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies/{ceremony}/credential`, {
            params: { path: { ceremony: started.id } },
            body: { credential },
          }),
        ),
      );
    }
    const handoff = await transport.handoff.prepare();
    try {
      const { verifier, challenge } = await pkcePair();
      const started = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies`, {
          body: { ...request, handoff: { codeChallenge: challenge, returnTo: handoff.returnTo } },
        }),
      );
      const returned = await handoff.open(handoffPageUrl(this.baseUrl, started.id));
      if (returned.ceremony !== started.id || returned.outcome === "cancelled") {
        throw new PasskeyCancelledError();
      }
      const claimed = unwrap(
        await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies/{ceremony}/claim`, {
          params: { path: { ceremony: started.id } },
          body: { codeVerifier: verifier, code: returned.code },
        }),
      );
      return this.#passkeyOutcome(claimed);
    } finally {
      handoff.dispose();
    }
  }

  /**
   * Signs in with a passkey offered among the username field's autofill suggestions
   * (`mediation: "conditional"`), in a page under the relying party's domain. It waits until
   * the user picks one, `signal` aborts it, or the ceremony is about to expire, which ends it
   * as cancelled: the server would refuse a pick after that. Throws `PasskeyCancelledError`
   * for all three, `PasskeyUnavailableError` when the server refuses to start it (nothing the
   * person asked for failed), and `ApiProblemError` when it refuses the passkey picked.
   */
  async runConditionalPasskeySignIn(rpId: string, signal: AbortSignal): Promise<PasskeyOutcome> {
    const start = await this.api.POST(`${API_PREFIX}/auth/passkey-ceremonies`, {
      body: { purpose: "signIn" },
    });
    if (start.data === undefined) {
      throw new PasskeyUnavailableError(problemOf(start.error, start.response).code);
    }
    const started = start.data;
    const ending = new AbortController();
    const end = () => {
      ending.abort();
    };
    signal.addEventListener("abort", end);
    const lifetime =
      Date.parse(started.expiresAt) - this.clock.now() - CONDITIONAL_EXPIRY_MARGIN_MS;
    const expiry = setTimeout(end, Math.max(0, lifetime));
    let credential: Record<string, unknown>;
    try {
      if (signal.aborted) {
        throw new PasskeyCancelledError();
      }
      credential = await runInPage("signIn", started.options, {
        mediation: "conditional",
        signal: ending.signal,
      });
    } catch (e) {
      if (ending.signal.aborted) {
        throw new PasskeyCancelledError();
      }
      throw e;
    } finally {
      clearTimeout(expiry);
      signal.removeEventListener("abort", end);
    }
    return this.#completeInPage(rpId, started.id, credential);
  }

  /**
   * Completes a ceremony this page ran. A passkey the server holds no longer is named to the
   * browser (`signalUnknownCredential`), so its passkey managers may stop offering it.
   */
  async #completeInPage(
    rpId: string,
    ceremony: string,
    credential: Record<string, unknown>,
  ): Promise<PasskeyOutcome> {
    const completed = await this.api.POST(
      `${API_PREFIX}/auth/passkey-ceremonies/{ceremony}/credential`,
      { params: { path: { ceremony } }, body: { credential } },
    );
    if (completed.error?.code === "passkeyUnknown" && typeof credential.id === "string") {
      signalUnknownCredential(rpId, credential.id);
    }
    return this.#passkeyOutcome(unwrap(completed));
  }

  #passkeyOutcome(result: Schemas["PasskeyCeremonyOutcome"]): PasskeyOutcome {
    switch (result.outcome) {
      case "signedIn":
        return { outcome: "signedIn", session: this.#adopt(result) };
      case "passkeyAdded":
        return {
          outcome: "passkeyAdded",
          passkey: result.passkey,
          recoveryCodes: result.recoveryCodes ?? null,
        };
      case "reauthenticated":
        return { outcome: "reauthenticated", verifiedUntil: result.verifiedUntil };
      case "handedOff":
        // Only a handed-off completion answers this, and the page, not the app, receives it.
        throw new Error("unexpected handedOff outcome");
    }
  }

  /**
   * Records that the account now has a second factor, lifting a server's requirement that it
   * add one. The app calls it once the user has seen the recovery codes that came with the
   * first factor, since lifting the requirement takes the enrollment screen, and anything it
   * shows, away.
   */
  markEnrolled(): void {
    const session = this.session;
    if (session?.twoFactorEnrollmentRequired === true) {
      this.#setSession({ ...session, twoFactorEnrollmentRequired: false });
    }
  }

  /** Stores the credentials of a completed sign-in. */
  #adopt(response: Schemas["LoginResponse"]): Session {
    const session: Session = {
      userId: response.userId,
      refreshToken: response.refreshToken,
      sessionToken: response.sessionToken,
      sessionTokenExpires: response.sessionTokenExpires,
      twoFactorEnrollmentRequired: response.twoFactorEnrollmentRequired,
    };
    return this.#setSession(session);
  }

  /**
   * Signs an assertion that the signed-in user is who they are, for them to sign in at
   * `audience`, another deployment, with `signInWithAssertion` there. Throws `ApiProblemError`
   * (`federationRefused`) when this deployment does not let its users go there.
   */
  async issueAssertion(audience: string): Promise<Schemas["Issued"]> {
    return unwrap(await this.api.POST(`${API_PREFIX}/auth/assertions`, { body: { audience } }));
  }

  /**
   * Signs in a user of another deployment with an assertion their home signed for this one,
   * and stores the session. `inviteCode` is a registration invite, which a first arrival needs
   * where this deployment asks one of accounts from elsewhere.
   */
  async signInWithAssertion(assertion: string, inviteCode?: string): Promise<Session> {
    const response = await this.api.POST(`${API_PREFIX}/auth/federated-sign-in`, {
      body: { assertion, ...(inviteCode === undefined ? {} : { inviteCode }) },
    });
    return this.#adopt(unwrap(response));
  }

  /** The other deployments the signed-in user has signed in to from here, most recent first. */
  async foreignDeployments(): Promise<Schemas["ForeignDeployment"][]> {
    return unwrap(await this.api.GET(`${API_PREFIX}/users/@me/foreign-deployments`)).data;
  }

  /** Stops the signed-in user's devices signing in at `domain`. */
  async forgetForeignDeployment(domain: string): Promise<void> {
    const result = await this.api.DELETE(`${API_PREFIX}/users/@me/foreign-deployments/{domain}`, {
      params: { path: { domain } },
    });
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /**
   * Starts a flow at an identity provider with a PKCE challenge of this client's. `returnTo` is
   * an app's return address (a loopback port or an `aspen:` URI, as a passkey hand-off's);
   * left out, the browser returns to the web client's `/sign-in/provider` page. Returns the flow,
   * whose `authorizeUrl` the browser is sent to, and the verifier to claim it with. `link` needs
   * a recent verification (`reauthenticationRequired`).
   */
  async startIdentityProviderFlow(
    provider: string,
    purpose: IdentityProviderPurpose,
    returnTo?: string,
  ): Promise<{ flow: Schemas["IdentityProviderFlow"]; verifier: string }> {
    const { verifier, challenge } = await pkcePair();
    const flow = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/identity-provider-flows`, {
        body: {
          provider,
          purpose,
          codeChallenge: challenge,
          ...(returnTo === undefined ? {} : { returnTo }),
        },
      }),
    );
    return { flow, verifier };
  }

  /**
   * Claims what the provider said, with the flow's verifier and the return code the browser
   * brought back, and stores the session a `signIn` flow made. Throws `ApiProblemError`:
   * `identityProviderFailed` (its detail says why), `identityProviderFlowExpired`,
   * `identityProviderUnavailable`, `identityTaken`, or `verificationFailed`.
   */
  async claimIdentityProviderFlow(
    flow: string,
    verifier: string,
    code: string,
  ): Promise<IdentityProviderOutcome> {
    const claimed = unwrap(
      await this.api.POST(`${API_PREFIX}/auth/identity-provider-flows/{flow}/claim`, {
        params: { path: { flow } },
        body: { codeVerifier: verifier, code },
      }),
    );
    switch (claimed.outcome) {
      case "signedIn":
        return claimed.status === "secondFactorRequired"
          ? { outcome: "secondFactorRequired", ticket: claimed.ticket, methods: claimed.methods }
          : { outcome: "signedIn", session: this.#adopt(claimed) };
      case "accountRequired":
        return { outcome: "accountRequired", offer: claimed, account: { flow, verifier } };
      case "linked":
        return { outcome: "linked", identity: claimed.identity };
      case "reauthenticated":
        return { outcome: "reauthenticated", verifiedUntil: claimed.verifiedUntil };
    }
  }

  /**
   * Makes the account an `accountRequired` claim offered, linked to the provider's identity, and
   * stores its session. Throws `ApiProblemError`: `usernameTaken` (another name may be tried
   * while the offer lasts), `validation`, `registrationInviteRequired` or
   * `registrationInviteInvalid`, and `identityProviderFlowExpired` once it has lapsed.
   */
  async createIdentityProviderAccount(
    pending: PendingAccount,
    account: { name: string; inviteCode?: string; email?: string; newsletter?: boolean },
  ): Promise<Session> {
    const made = await this.api.POST(`${API_PREFIX}/auth/identity-provider-flows/{flow}/account`, {
      params: { path: { flow: pending.flow } },
      body: {
        codeVerifier: pending.verifier,
        // Composed (NFC), as the server requires a new name to be, whatever the keyboard sent.
        name: account.name.normalize("NFC"),
        ...(account.inviteCode === undefined ? {} : { inviteCode: account.inviteCode }),
        ...(account.email === undefined ? {} : { email: account.email }),
        ...(account.newsletter === undefined ? {} : { newsletter: account.newsletter }),
      },
    });
    return this.#adopt(unwrap(made));
  }

  /**
   * Runs a flow end to end in the system browser, as the desktop and mobile apps do, through a
   * passkey hand-off's return address: starts it, opens the provider's sign-in, waits for the
   * browser to come back, and claims what it brought. Throws `PasskeyCancelledError` when the
   * browser is closed or the hand-off gives up waiting, and `ApiProblemError` as
   * `claimIdentityProviderFlow` does.
   */
  async runIdentityProviderHandoff(
    provider: string,
    purpose: IdentityProviderPurpose,
    handoff: PasskeyHandoff,
  ): Promise<IdentityProviderOutcome> {
    const session = await handoff.prepare();
    try {
      const { flow, verifier } = await this.startIdentityProviderFlow(
        provider,
        purpose,
        session.returnTo,
      );
      const returned = await session.open(flow.authorizeUrl);
      if (returned.ceremony !== flow.id || returned.outcome !== "done" || returned.code === null) {
        throw new PasskeyCancelledError();
      }
      return await this.claimIdentityProviderFlow(flow.id, verifier, returned.code);
    } finally {
      session.dispose();
    }
  }

  /**
   * Registers this sign-in's phone to be woken (`spec/push.md`): the endpoint its relay gave
   * it, and its keys, base64url.
   */
  async registerPushSubscription(
    body: Schemas["PushSubscriptionRequest"],
  ): Promise<Schemas["PushSubscription"]> {
    const result = await this.api.POST(`${API_PREFIX}/users/@me/push-subscriptions`, { body });
    if (result.data === undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
    return result.data;
  }

  /** Stops waking a phone through a subscription `registerPushSubscription` made. */
  async deletePushSubscription(id: string): Promise<void> {
    const result = await this.api.DELETE(
      `${API_PREFIX}/users/@me/push-subscriptions/{subscription}`,
      { params: { path: { subscription: id } } },
    );
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /**
   * Forgets the session locally without telling the server, as when another deployment's
   * session is abandoned and its server may be unreachable.
   */
  forgetSession(): void {
    this.#setSession(null);
  }

  /**
   * Creates an account. `inviteCode` is the registration invite, which some servers require;
   * `email` an address for it, which some require too, mailed a code to verify it; and
   * `newsletter` whether that address receives the deployment's newsletter. Registration does
   * not sign the user in; callers typically follow it with `login`. Throws `ApiProblemError`
   * (`usernameTaken`, `validation`, `passwordRequirementsNotMet`) on failure.
   */
  async register(
    name: string,
    password: string,
    options: { inviteCode?: string; email?: string; newsletter?: boolean } = {},
  ): Promise<Schemas["User"]> {
    const result = await this.api.POST(`${API_PREFIX}/users`, {
      body: {
        // Composed (NFC), as the server requires a new name to be, whatever the keyboard sent.
        name: name.normalize("NFC"),
        password,
        ...(options.inviteCode === undefined ? {} : { inviteCode: options.inviteCode }),
        ...(options.email === undefined ? {} : { email: options.email }),
        ...(options.newsletter === undefined ? {} : { newsletter: options.newsletter }),
      },
    });
    return unwrap(result);
  }

  /**
   * Begins resetting a forgotten password: answers with the reset's id and the account's
   * verified email address, masked. Needs no session. Throws `ApiProblemError`
   * (`passwordResetUnavailable`, whose detail says why) when it cannot be reset by email.
   */
  async startPasswordReset(username: string): Promise<Schemas["PasswordReset"]> {
    return unwrap(
      await this.api.POST(`${API_PREFIX}/auth/password-resets`, { body: { username } }),
    );
  }

  /**
   * Mails the reset's code to the account's address when `address` is that whole address,
   * resolving the same whether or not it is, so the next step can only say a code is on its way
   * if the address was right. Throws `ApiProblemError` (`passwordResetExpired`,
   * `tooManyAttempts`).
   */
  async sendPasswordResetCode(reset: string, address: string): Promise<void> {
    const result = await this.api.POST(`${API_PREFIX}/auth/password-resets/{reset}/codes`, {
      params: { path: { reset } },
      body: { address },
    });
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /**
   * Sets a new password with the code mailed for the reset; every sign-in of the account ends.
   * Throws `ApiProblemError` (`verificationFailed`, `passwordRequirementsNotMet`,
   * `passwordResetExpired`, `tooManyAttempts`).
   */
  async completePasswordReset(reset: string, code: string, newPassword: string): Promise<void> {
    const result = await this.api.POST(`${API_PREFIX}/auth/password-resets/{reset}/completion`, {
      params: { path: { reset } },
      body: { code, newPassword },
    });
    if (result.error !== undefined) {
      throw new ApiProblemError(problemOf(result.error, result.response));
    }
  }

  /**
   * Revokes the refresh token server-side and forgets the session locally. The local state is
   * cleared even if the server cannot be reached, so the user is never stuck logged in.
   */
  async logout(): Promise<void> {
    const session = this.session;
    if (session === null) {
      return;
    }
    try {
      await this.api.POST(`${API_PREFIX}/auth/logout`, {
        body: { refreshToken: session.refreshToken },
      });
    } finally {
      this.#setSession(null);
    }
  }

  /**
   * Exchanges the refresh token for a new session token. Returns `false` (and clears the
   * session) when the refresh token itself is rejected, which means the user must log in again.
   * Refused for going too fast, it tries once more after the server's `Retry-After`, spread
   * (`serverDelayMs`), when that is at most `RATE_LIMIT_RETRY_MAX_MS`.
   */
  refreshSession(): Promise<boolean> {
    this.#refreshing ??= this.#refreshSessionUncached().finally(() => {
      this.#refreshing = null;
    });
    return this.#refreshing;
  }

  /** Whether the session token is about to expire, by the clock of the server that set it. */
  #expiresSoon(session: Session): boolean {
    return sessionTokenExpiresSoon(session, this.#refreshLeewayMs, this.clock.now());
  }

  /**
   * The session token to present out of band, for example in the event stream's `identify`
   * frame. Refreshes first when the token is about to expire, or unconditionally when
   * `forceRefresh` is set because the previous token was just rejected. `null` means there is
   * no usable session and the user must log in again.
   */
  async freshSessionToken(options: { forceRefresh?: boolean } = {}): Promise<string | null> {
    let session = this.session;
    if (session === null) {
      return null;
    }
    if (options.forceRefresh === true || this.#expiresSoon(session)) {
      await this.refreshSession();
      session = this.session;
    }
    return session?.sessionToken ?? null;
  }

  async #refreshSessionUncached(): Promise<boolean> {
    const session = this.session;
    if (session === null) {
      return false;
    }
    // Bypass the authenticated wrapper: this request must not itself trigger a refresh.
    const send = () =>
      this.#fetch(`${this.baseUrl}${API_PREFIX}/auth/token-refresh`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ refreshToken: session.refreshToken }),
      });
    let response = await send();
    const waitMs = response.status === 429 ? retryAfterOf(response) : null;
    if (waitMs !== null && waitMs <= RATE_LIMIT_RETRY_MAX_MS) {
      await this.#sleep(serverDelayMs(waitMs));
      response = await send();
    }
    if (response.status === 401) {
      this.#setSession(null);
      return false;
    }
    if (!response.ok) {
      // Transient server trouble; keep the session and let the caller surface the error.
      return false;
    }
    const body = (await response.json()) as Schemas["TokenRefreshResponse"];
    this.#setSession({
      ...session,
      sessionToken: body.sessionToken,
      sessionTokenExpires: body.sessionTokenExpires,
    });
    return true;
  }

  /**
   * Calls a plugin's route as the signed-in user, for a plugin's view (`spec/plugins.md`,
   * Views). Plugins' routes are each plugin's own, outside the OpenAPI document, so the URL is
   * built here, each segment of `path` encoded; the session's token is sent as for any request,
   * refreshed first when it is about to expire. A route under `aspen/` is the server's alone to
   * call, and answers not found. A route's answer is the plugin's own, so it is handed back as
   * it came: its `401` does not refresh the session, its `403` flags nothing, and its `429` is
   * not waited out (`#pluginFetch`).
   */
  async pluginRoute(
    plugin: string,
    request: { method: string; path: string; query?: string; body?: string; contentType?: string },
  ): Promise<{ status: number; contentType: string | null; body: string }> {
    // The path comes from a plugin's page, which must not reach beyond the plugin's routes:
    // `.` and `..` would be resolved away by the URL, so they are refused, as is a method
    // a route is never called with.
    const segments = request.path.split("/").filter((segment) => segment !== "");
    if (
      segments.some((segment) => segment === "." || segment === "..") ||
      !PLUGIN_ROUTE_METHODS.has(request.method)
    ) {
      return { status: 400, contentType: null, body: "" };
    }
    const path = segments.map(encodeURIComponent).join("/");
    const query = request.query === undefined || request.query === "" ? "" : `?${request.query}`;
    const url = `${this.baseUrl}${API_PREFIX}/plugins/${encodeURIComponent(plugin)}/routes/${path}${query}`;
    const headers: Record<string, string> = {};
    if (request.body !== undefined) {
      headers["content-type"] = request.contentType ?? "application/json";
    }
    const response = await this.#pluginFetch(
      new Request(url, {
        method: request.method,
        headers,
        ...(request.body === undefined ? {} : { body: request.body }),
      }),
    );
    return {
      status: response.status,
      contentType: response.headers.get("content-type"),
      body: await response.text(),
    };
  }

  /**
   * Presses a button of a message's card, which calls its plugin as the user, and answers the
   * status. The answer is the plugin's, so it is fetched as a route's is (`#pluginFetch`): what
   * a plugin answers cannot refresh the session, flag it, or put words in the app's mouth.
   */
  async pressCardButton(messageId: string, button: string): Promise<number> {
    const result = await this.api.POST("/api/v1/messages/{message}/card/buttons/{button}", {
      params: { path: { message: messageId, button } },
      parseAs: "text",
      fetch: (request) => this.#pluginFetch(request),
    });
    return result.response.status;
  }

  /**
   * A request to a plugin's route, or a card's button, as the user, without the handling the API's own answers get:
   * a plugin chooses its status codes and bodies, so one that answered `401`, or `403` with a
   * Problem naming a requirement, would otherwise refresh the session or put the app behind an
   * enrollment screen.
   */
  async #pluginFetch(request: Request): Promise<Response> {
    let session = this.session;
    if (session !== null && this.#expiresSoon(session)) {
      await this.refreshSession();
      session = this.session;
    }
    return this.#fetch(session === null ? request : withBearer(request, session.sessionToken));
  }

  async #authenticatedFetch(request: Request): Promise<Response> {
    const retry = request.method === "GET" || request.method === "HEAD" ? request.clone() : null;
    const response = await this.#sessionFetch(request);
    if (response.status !== 429 || retry === null) {
      return response;
    }
    const waitMs = retryAfterOf(response);
    if (waitMs === null || waitMs > RATE_LIMIT_RETRY_MAX_MS) {
      return response;
    }
    await this.#sleep(waitMs);
    return this.#sessionFetch(retry);
  }

  async #sessionFetch(request: Request): Promise<Response> {
    let session = this.session;
    if (session !== null && this.#expiresSoon(session)) {
      await this.refreshSession();
      session = this.session;
    }
    if (session === null) {
      return this.#anonymousFetch(request);
    }
    // Keep an unread copy so the request can be replayed after a refresh.
    const retry = request.clone();
    const response = await this.#fetch(withBearer(request, session.sessionToken));
    if (response.status === 403) {
      await this.#noticeEnrollmentProblem(response);
    }
    if (response.status !== 401) {
      return response;
    }
    const refreshed = await this.refreshSession();
    const fresh = this.session;
    if (!refreshed || fresh === null) {
      return response;
    }
    return this.#fetch(withBearer(retry, fresh.sessionToken));
  }

  /**
   * A request without a session, which presents this server's device credential. Refused for
   * lacking one, it earns one and is sent once more. Throws `DevicePuzzleRefusedError` when the
   * server's puzzle is one this client will not solve, and `UnreachableError` when a step of
   * earning one got no answer. When a step was answered with a failure (the server busy, or too
   * many asked of it), the caller is given that answer, which says what went wrong, rather than
   * the refusal that only says a credential was needed.
   */
  async #anonymousFetch(request: Request): Promise<Response> {
    const retry = request.clone();
    const response = await this.#fetchAsDevice(request);
    if (response.status !== 401 || !(await isProblemCode(response, "deviceCredentialRequired"))) {
      return response;
    }
    this.#earning ??= this.#earnDevice().finally(() => {
      this.#earning = null;
    });
    const earning = await this.#earning;
    if (earning instanceof DevicePuzzleRefusedError) {
      throw earning;
    }
    if (earning !== "earned") {
      // Every caller refused together shares one earning, so each reads a copy of its answer.
      return earning.failed.clone();
    }
    return this.#fetchAsDevice(retry);
  }

  async #fetchAsDevice(request: Request): Promise<Response> {
    const credential = this.#deviceStore.load();
    const response = await this.#fetch(
      credential === null ? request : withHeader(request, DEVICE_HEADER, credential),
    );
    const renewed = response.headers.get(RENEWAL_HEADER);
    if (renewed !== null && renewed !== "") {
      this.#deviceStore.save(renewed);
    }
    return response;
  }

  /**
   * Earns a device credential: asks for a challenge, solves it, and redeems the solution. A
   * challenge that expired while a slow device solved it is asked for once more. Settles
   * whatever the server asks: a puzzle harder than `MAX_PUZZLE_BITS`, or not solved within
   * `PUZZLE_TIME_LIMIT_MS`, is refused.
   */
  async #earnDevice(): Promise<Earning> {
    // openapi-fetch reads each answer's body, so an unread copy of the last is kept to give on.
    let last: Response | null = null;
    const raw = async (request: Request) => {
      const response = await this.#fetch(request);
      last = response.clone();
      return response;
    };
    const failed = (): Earning => {
      if (last === null) {
        throw new Error("earning a device credential failed before any answer");
      }
      return { failed: last };
    };
    for (let attempt = 0; attempt < 2; attempt++) {
      const asked = await this.api.POST("/api/v1/auth/device-challenges", { fetch: raw });
      if (asked.data === undefined) {
        return failed();
      }
      const { challenge, difficulty } = asked.data;
      if (!Number.isInteger(difficulty) || difficulty < 0 || difficulty > MAX_PUZZLE_BITS) {
        return new DevicePuzzleRefusedError(
          this.baseUrl,
          `${this.baseUrl} asks for ${String(difficulty)} bits, more than ${String(MAX_PUZZLE_BITS)}`,
        );
      }
      const nonce = await this.#solveInTime(decodeChallenge(challenge), difficulty);
      if (nonce === null) {
        return new DevicePuzzleRefusedError(
          this.baseUrl,
          `${this.baseUrl}'s puzzle was not solved within ${String(PUZZLE_TIME_LIMIT_MS / 1000)} seconds`,
        );
      }
      const earned = await this.api.POST("/api/v1/auth/device-credentials", {
        body: { challenge, nonce },
        fetch: raw,
      });
      if (earned.data !== undefined) {
        this.#deviceStore.save(earned.data.credential);
        return "earned";
      }
      if (problemOf(earned.error, earned.response).code !== "deviceChallengeInvalid") {
        return failed();
      }
    }
    return failed();
  }

  /**
   * The solver's nonce, or `null` when it fails or `PUZZLE_TIME_LIMIT_MS` passes first, after
   * which it is told to stop. Settles at the limit even if a solver ignores being told.
   */
  async #solveInTime(challenge: Uint8Array, difficulty: number): Promise<number | null> {
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        this.#solvePuzzle(challenge, difficulty, controller.signal).catch(() => null),
        new Promise<null>((resolve) => {
          timer = globalThis.setTimeout(() => {
            resolve(null);
          }, PUZZLE_TIME_LIMIT_MS);
        }),
      ]);
    } finally {
      globalThis.clearTimeout(timer);
      controller.abort();
    }
  }

  /**
   * A server that has started requiring a second factor answers every request of an account
   * without one this way, and one requiring a verified email address every request of an
   * account whose address is not. Flagging the session lets the app show the screen that meets
   * the requirement instead of failing everywhere.
   */
  async #noticeEnrollmentProblem(response: Response): Promise<void> {
    let body: unknown;
    try {
      body = await response.clone().json();
    } catch {
      return;
    }
    if (isProblem(body) && body.code === "twoFactorEnrollmentRequired") {
      this.noticeEnrollmentRequired();
    }
    if (isProblem(body) && body.code === "emailVerificationRequired") {
      this.noticeVerificationRequired();
    }
  }

  /**
   * Flags the session as owing the verified email address the deployment requires, as a refused
   * request or the event stream's close says, so the app shows the verification screen.
   */
  noticeVerificationRequired(): void {
    const session = this.session;
    if (session !== null && session.emailVerificationRequired !== true) {
      this.#setSession({ ...session, emailVerificationRequired: true });
    }
  }

  /**
   * Records that the account's email address is verified, or that it no longer has one to
   * verify, lifting the verification screen.
   */
  markEmailVerified(): void {
    const session = this.session;
    if (session?.emailVerificationRequired === true) {
      this.#setSession({ ...session, emailVerificationRequired: false });
    }
  }

  /**
   * Flags the session as owing a second factor the deployment requires, as a refused request or
   * the event stream's close says, so the app shows the enrollment screen.
   */
  noticeEnrollmentRequired(): void {
    const session = this.session;
    if (session !== null && session.twoFactorEnrollmentRequired !== true) {
      this.#setSession({ ...session, twoFactorEnrollmentRequired: true });
    }
  }

  /**
   * The session kept for this deployment, if it is this deployment's. One issued by another is
   * forgotten, and one that records none is forgotten or recorded as this deployment's, as
   * `unrecorded` says.
   */
  #kept(unrecorded: UnrecordedSession): Session | null {
    const kept = this.#store.load();
    if (kept === null) {
      return null;
    }
    if (!sessionIsFrom(kept, this.#origin, unrecorded)) {
      this.#store.clear();
      return null;
    }
    if (kept.server === undefined) {
      const recorded = { ...kept, server: this.#origin };
      this.#store.save(recorded);
      return recorded;
    }
    return kept;
  }

  /** Keeps `session`, recording this deployment as its issuer, and tells those listening. */
  #setSession(session: null): null;
  #setSession(session: Session): Session;
  #setSession(given: Session | null): Session | null {
    const session = given === null ? null : { ...given, server: this.#origin };
    if (session === null) {
      this.#store.clear();
    } else {
      this.#store.save(session);
    }
    this.#session = session;
    this.#onSessionChange?.(session);
    for (const listener of this.#listeners) {
      listener(session);
    }
    return session;
  }
}

function withBearer(request: Request, token: string): Request {
  return withHeader(request, "authorization", `Bearer ${token}`);
}

function withHeader(request: Request, name: string, value: string): Request {
  const headers = new Headers(request.headers);
  headers.set(name, value);
  return new Request(request, { headers });
}

/** Whether `response` is a Problem with `code`, read from a copy so the body stays unread. */
async function isProblemCode(response: Response, code: string): Promise<boolean> {
  try {
    const body: unknown = await response.clone().json();
    return isProblem(body) && body.code === code;
  } catch {
    return false;
  }
}

/**
 * Extracts a Problem from an openapi-fetch failure. The server always sends one, but a proxy or
 * a dropped connection may not; those become a synthetic `internal` Problem.
 */
export function problemOf(error: unknown, response: Response | undefined): Problem {
  if (isProblem(error)) {
    return error;
  }
  const status = response?.status ?? 0;
  const statusText = response?.statusText ?? "";
  return transportProblem(
    statusText.length > 0 ? `${String(status)} ${statusText}` : "no response",
    status,
  );
}

/**
 * How long `response`'s `Retry-After` asks to wait, in milliseconds, or `null` when it asks for
 * no wait. The server gives it in seconds.
 */
export function retryAfterOf(response: Response | undefined): number | null {
  const seconds = Number(response?.headers.get("retry-after") ?? Number.NaN);
  return Number.isFinite(seconds) && seconds > 0 ? seconds * 1000 : null;
}

/** Unwraps an openapi-fetch result, throwing `ApiProblemError` instead of returning `error`. */
export function unwrap<T>(result: { data?: T; error?: unknown; response: Response }): T {
  if (result.data !== undefined) {
    return result.data;
  }
  throw new ApiProblemError(problemOf(result.error, result.response));
}
