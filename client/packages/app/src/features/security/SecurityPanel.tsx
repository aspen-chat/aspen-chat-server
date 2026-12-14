import {
  ApiProblemError,
  PasskeyCancelledError,
  type LinkedIdentity,
  type Passkey,
  type PasskeyTransport,
} from "@aspen/protocol";
import { KeyIcon, LinkBreakIcon, PencilSimpleIcon, TrashIcon } from "@phosphor-icons/react";
import { useCallback, useState } from "react";
import { Button, FieldError, Form, Input, Label, Text, TextField } from "react-aria-components";
import { useAspenClient } from "@/api/context";
import { useMe } from "@/api/hooks";
import { passwordHint, shortPassword } from "@/features/auth/password";
import { OtherDeviceSignIn } from "@/features/auth/OtherDeviceSignIn";
import { useSignalAcceptedPasskeys } from "@/features/auth/passkeySignals";
import { detectShell } from "@/config";
import {
  alertClass,
  fieldClass,
  hintClass,
  inputClass,
  labelClass,
  primaryButtonClass,
} from "@/features/auth/styles";
import { planeClass, secondaryButtonClass } from "@/features/invites/dialog";
import { formString } from "@/forms";
import { useUnsavedChanges } from "@/features/layout/unsavedChanges";
import { limitProp, useLimits } from "@/features/auth/deploymentProfile";
import { useMessages } from "@/i18n/context";
import { useDateFormat } from "@/i18n/format";
import { format } from "@/i18n/messages";
import * as api from "./api";
import { QrCode } from "@/features/qr/QrCode";
import { DeleteAccountButton } from "./DeleteAccount";
import { RecoveryCodesDialog } from "./RecoveryCodesDialog";
import { ReauthProvider } from "./reauth";
import { useReauth } from "./reauthContext";
import { useSecuritySettings } from "./useSecuritySettings";
import { LoadingLabel, Skeleton } from "@/features/layout/Skeleton";
import { useIdentityProviders, useProviderFlow } from "@/features/auth/identityProviders";
import { toast } from "@/features/layout/toast";
import { Tooltip } from "@/features/layout/Tooltip";
import { settingAnchor } from "@/features/settings-search/anchor";

function errorText(e: unknown): string | null {
  if (e instanceof PasskeyCancelledError) {
    return null;
  }
  return e instanceof ApiProblemError ? e.message : String(e);
}

const DATE: Intl.DateTimeFormatOptions = { dateStyle: "medium" };

/**
 * The password, authenticator app, passkeys, identity providers, recovery codes, signing in
 * other devices by a QR code, and signing out everywhere else. Changes that need a fresh
 * verification ask for one first. `changes` counts `securityChanged` events, on each of which the
 * settings are read again; the enrollment screen, which has no event stream, leaves it at 0.
 */
export function SecurityPanel({
  transport,
  changes = 0,
}: {
  transport: PasskeyTransport | null;
  changes?: number;
}) {
  const m = useMessages();
  const { settings, failed, reload } = useSecuritySettings(changes);
  if (settings === null) {
    if (failed) {
      return <p className={hintClass}>{m.security.loadFailed}</p>;
    }
    return (
      <div aria-busy="true" className="flex flex-col gap-3">
        <LoadingLabel text={m.security.loading} />
        {["h-28", "h-20", "h-24"].map((height) => (
          <Skeleton key={height} className={height + " w-full rounded-lg"} />
        ))}
      </div>
    );
  }
  return (
    <ReauthProvider settings={settings} transport={transport}>
      <Sections settings={settings} transport={transport} reload={reload} />
    </ReauthProvider>
  );
}

function Sections({
  settings,
  transport,
  reload,
}: {
  settings: api.SecuritySettings;
  transport: PasskeyTransport | null;
  reload: () => Promise<void>;
}) {
  const m = useMessages();
  const client = useAspenClient();
  const me = useMe();
  const [codes, setCodes] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useSignalAcceptedPasskeys(settings, transport);
  /** Runs a change, shows any new recovery codes, and reloads the settings. */
  const change = useCallback(
    async (run: () => Promise<string[] | null | undefined>) => {
      setError(null);
      try {
        const issued = await run();
        if (issued != null) {
          setCodes(issued);
        }
      } catch (e) {
        setError(errorText(e));
      }
      await reload();
    },
    [reload],
  );
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm">
        {settings.twoFactorEnabled ? m.security.twoFactorOn : m.security.twoFactorOff}
        {settings.twoFactorRequired && ` ${m.security.twoFactorRequired}`}
      </p>
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
      {/* A user of another deployment has no password here: their home holds it. */}
      {me?.homeDomain == null && (
        <PasswordSection
          hasPassword={api.hasPassword(settings)}
          onSet={() => {
            void reload();
          }}
        />
      )}
      <AuthenticatorSection settings={settings} change={change} />
      <PasskeySection settings={settings} transport={transport} change={change} />
      {/* A user of another deployment signs in through their home's providers. */}
      {me?.homeDomain == null && <IdentitySection settings={settings} change={change} />}
      <RecoverySection settings={settings} change={change} />
      {/* A user of another deployment signs devices in at home; an account still owing a
          second factor has no sign-in to give. */}
      {me?.homeDomain == null && client.session?.twoFactorEnrollmentRequired !== true && (
        <OtherDevicesSection />
      )}
      {/* A user of another deployment's sign-ins are their home's to end, and an account still
          owing a second factor may do nothing else first. */}
      {me?.homeDomain == null && client.session?.twoFactorEnrollmentRequired !== true && (
        <SignOutEverywhereSection />
      )}
      {/* A user of another deployment deletes their account at home, which tells the
          deployments they use. */}
      {me?.homeDomain == null && <DeleteAccountSection />}
      <RecoveryCodesDialog
        codes={codes}
        onClose={() => {
          setCodes(null);
          // Codes come with the first second factor; once they are saved, a server's
          // requirement to add one is met.
          client.markEnrolled();
        }}
      />
    </div>
  );
}

type Change = (run: () => Promise<string[] | null | undefined>) => Promise<void>;

function SectionHeading({ id, children }: { id: string; children: string }) {
  return (
    <h3 id={id} className="text-sm font-semibold text-ink-muted">
      {children}
    </h3>
  );
}

/**
 * Changing the password: the current one, then the new one twice, which the browser's password
 * manager can fill and save. Wrong or too short, the field at fault says so; changed, the
 * section says where the user is still signed in. An account without a password (one made
 * through an identity provider) sets its first the same way, without a current one, after
 * verifying again; `onSet` reloads the settings, which then say it has one.
 */
function PasswordSection({ hasPassword, onSet }: { hasPassword: boolean; onSet: () => void }) {
  const m = useMessages();
  const limits = useLimits();
  const client = useAspenClient();
  const withReauth = useReauth();
  const me = useMe();
  const [open, setOpen] = useState(false);
  /** Whether anything has been typed into the open form, which closing the dialog would lose. */
  const [typed, setTyped] = useState(false);
  useUnsavedChanges(open && typed);
  const [pending, setPending] = useState(false);
  /** What was last done, as the section then says: a password changed, or a first one set. */
  const [changed, setChanged] = useState<"changed" | "set" | null>(null);
  const [errors, setErrors] = useState<{
    current?: string | undefined;
    password?: string | undefined;
    confirm?: string | undefined;
    form?: string | undefined;
  }>({});

  // A field marked invalid blocks the form's next submission, so its error goes as soon as the
  // field is edited.
  const clearError = (field: "current" | "password" | "confirm") => {
    setErrors((shown) => (shown[field] === undefined ? shown : { ...shown, [field]: undefined }));
  };

  async function submit(form: HTMLFormElement) {
    const data = new FormData(form);
    const current = hasPassword ? formString(data, "currentPassword") : null;
    const password = formString(data, "newPassword");
    const confirm = formString(data, "confirmPassword");
    setErrors({});
    const short = shortPassword(m, password, limits);
    if (short !== null) {
      setErrors({ password: short });
      return;
    }
    if (password !== confirm) {
      setErrors({ confirm: m.passwordsDoNotMatch });
      return;
    }
    setPending(true);
    try {
      // `withReauth` answers `undefined` when the user declines to verify, so the change
      // answers `true` to tell its success apart.
      const done = await withReauth(async () => {
        await api.changePassword(client, current, password);
        return true;
      });
      if (done === true) {
        setOpen(false);
        setChanged(hasPassword ? "changed" : "set");
        if (!hasPassword) {
          onSet();
        }
      }
    } catch (e) {
      if (e instanceof ApiProblemError && e.code === "oldPasswordIncorrect") {
        setErrors({ current: e.message });
      } else if (e instanceof ApiProblemError && e.code === "passwordRequirementsNotMet") {
        setErrors({ password: e.message });
      } else {
        const text = errorText(e);
        setErrors(text === null ? {} : { form: text });
      }
    } finally {
      setPending(false);
    }
  }

  return (
    <section
      aria-labelledby="security-password"
      className={planeClass}
      {...settingAnchor("user.security.password")}
    >
      <SectionHeading id="security-password">{m.security.passwordHeading}</SectionHeading>
      {!open ? (
        <div className="flex items-center justify-between gap-2">
          <p className="text-sm">
            {changed === "changed"
              ? m.security.passwordChanged
              : changed === "set"
                ? m.security.passwordSet
                : hasPassword
                  ? m.security.passwordHint
                  : m.security.passwordNone}
          </p>
          <Button
            onPress={() => {
              setErrors({});
              setChanged(null);
              setTyped(false);
              setOpen(true);
            }}
            className={secondaryButtonClass + " shrink-0"}
          >
            {hasPassword ? m.security.changePassword : m.security.setPassword}
          </Button>
        </div>
      ) : (
        <Form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            void submit(event.currentTarget);
          }}
        >
          {/* Tells a password manager whose password this is, so it updates the right entry. */}
          <input
            type="text"
            name="username"
            autoComplete="username"
            value={me?.name ?? ""}
            readOnly
            hidden
          />
          {hasPassword && (
            <TextField
              name="currentPassword"
              type="password"
              onChange={() => {
                setTyped(true);
                clearError("current");
              }}
              isRequired
              autoFocus
              autoComplete="current-password"
              isInvalid={errors.current !== undefined}
              className={fieldClass}
            >
              <Label className={labelClass}>{m.security.currentPassword}</Label>
              <Input className={inputClass} />
              <FieldError className="text-sm text-danger">{errors.current}</FieldError>
            </TextField>
          )}
          <TextField
            name="newPassword"
            type="password"
            onChange={() => {
              setTyped(true);
              clearError("password");
            }}
            isRequired
            autoFocus={!hasPassword}
            autoComplete="new-password"
            isInvalid={errors.password !== undefined}
            className={fieldClass}
          >
            <Label className={labelClass}>{m.security.newPassword}</Label>
            <Input className={inputClass} />
            {errors.password === undefined ? (
              <Text slot="description" className={hintClass}>
                {passwordHint(m, limits)}
              </Text>
            ) : (
              <FieldError className="text-sm text-danger">{errors.password}</FieldError>
            )}
          </TextField>
          <TextField
            name="confirmPassword"
            type="password"
            onChange={() => {
              setTyped(true);
              clearError("confirm");
            }}
            isRequired
            autoComplete="new-password"
            isInvalid={errors.confirm !== undefined}
            className={fieldClass}
          >
            <Label className={labelClass}>{m.security.confirmNewPassword}</Label>
            <Input className={inputClass} />
            <FieldError className="text-sm text-danger">{errors.confirm}</FieldError>
          </TextField>
          {errors.form !== undefined && (
            <p role="alert" className={alertClass}>
              {errors.form}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button
              onPress={() => {
                setOpen(false);
              }}
              className={secondaryButtonClass}
            >
              {m.security.cancel}
            </Button>
            <Button type="submit" isDisabled={pending} className={primaryButtonClass}>
              {pending
                ? hasPassword
                  ? m.security.changingPassword
                  : m.security.settingPassword
                : hasPassword
                  ? m.security.changePassword
                  : m.security.setPassword}
            </Button>
          </div>
        </Form>
      )}
    </section>
  );
}

function AuthenticatorSection({
  settings,
  change,
}: {
  settings: api.SecuritySettings;
  change: Change;
}) {
  const m = useMessages();
  const client = useAspenClient();
  const withReauth = useReauth();
  const [enrollment, setEnrollment] = useState<api.TotpEnrollment | null>(null);
  const [confirmError, setConfirmError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  async function begin() {
    await change(async () => {
      const started = await withReauth(() => api.beginTotp(client));
      if (started !== undefined) {
        setConfirmError(null);
        setEnrollment(started);
      }
      return null;
    });
  }

  async function confirm(code: string) {
    setPending(true);
    setConfirmError(null);
    try {
      const issued = await withReauth(() => api.confirmTotp(client, code));
      setEnrollment(null);
      await change(() => Promise.resolve(issued));
    } catch (e) {
      setConfirmError(errorText(e));
    } finally {
      setPending(false);
    }
  }

  return (
    <section
      aria-labelledby="security-authenticator"
      className={planeClass}
      {...settingAnchor("user.security.authenticator")}
    >
      <SectionHeading id="security-authenticator">{m.security.authenticatorHeading}</SectionHeading>
      {enrollment === null ? (
        <div className="flex items-center justify-between gap-2">
          <p className="text-sm">
            {settings.totp ? m.security.authenticatorOn : m.security.authenticatorOff}
          </p>
          {settings.totp ? (
            <Button
              onPress={() => {
                void change(async () => {
                  await withReauth(() => api.removeTotp(client));
                  return null;
                });
              }}
              className={secondaryButtonClass + " text-danger"}
            >
              {m.security.remove}
            </Button>
          ) : (
            <Button
              onPress={() => {
                void begin();
              }}
              className={secondaryButtonClass}
            >
              {m.security.setUp}
            </Button>
          )}
        </div>
      ) : (
        <Form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            void confirm(formString(new FormData(event.currentTarget), "code"));
          }}
        >
          <p className={hintClass}>{m.security.scanPrompt}</p>
          <div className="flex flex-wrap items-center gap-4">
            <QrCode text={enrollment.uri} label={m.security.qrLabel} />
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <span className={labelClass}>{m.security.secretLabel}</span>
              <code className="break-all rounded bg-surface px-2 py-1 text-sm select-all">
                {enrollment.secret.replace(/(.{4})/g, "$1 ").trim()}
              </code>
            </div>
          </div>
          <TextField
            name="code"
            isRequired
            autoFocus
            autoComplete="one-time-code"
            inputMode="numeric"
            className={fieldClass}
          >
            <Label className={labelClass}>{m.security.confirmCodeLabel}</Label>
            <Input className={inputClass + " font-mono tracking-widest"} />
            <FieldError className="text-sm text-danger" />
          </TextField>
          {confirmError !== null && (
            <p role="alert" className={alertClass}>
              {confirmError}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button
              onPress={() => {
                setEnrollment(null);
              }}
              className={secondaryButtonClass}
            >
              {m.security.cancel}
            </Button>
            <Button type="submit" isDisabled={pending} className={primaryButtonClass}>
              {pending ? m.twoFactor.verifying : m.security.turnOn}
            </Button>
          </div>
        </Form>
      )}
    </section>
  );
}

function PasskeySection({
  settings,
  transport,
  change,
}: {
  settings: api.SecuritySettings;
  transport: PasskeyTransport | null;
  change: Change;
}) {
  const m = useMessages();
  const limits = useLimits();
  const client = useAspenClient();
  const withReauth = useReauth();
  const [pending, setPending] = useState(false);
  return (
    <section
      aria-labelledby="security-passkeys"
      className={planeClass}
      {...settingAnchor("user.security.passkeys")}
    >
      <SectionHeading id="security-passkeys">{m.security.passkeysHeading}</SectionHeading>
      <p className={hintClass}>{m.security.passkeysHint}</p>
      {settings.passkeys.length === 0 ? (
        <p className="text-sm">{m.security.noPasskeys}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {settings.passkeys.map((passkey) => (
            <PasskeyRow key={passkey.id} passkey={passkey} change={change} />
          ))}
        </ul>
      )}
      {transport === null ? (
        <p className={hintClass}>{m.security.passkeysUnavailable}</p>
      ) : (
        <Form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const form = event.currentTarget;
            const name = formString(new FormData(form), "name").trim();
            setPending(true);
            void change(async () => {
              const added = await withReauth(() =>
                client.runPasskeyCeremony(
                  { purpose: "register", ...(name.length > 0 ? { name } : {}) },
                  transport,
                ),
              );
              form.reset();
              return added?.outcome === "passkeyAdded" ? added.recoveryCodes : null;
            }).finally(() => {
              setPending(false);
            });
          }}
        >
          {/* The name shrinks to leave the button room, down to a width that still reads, and
              the button wraps below it on a screen narrower than that. */}
          <TextField
            name="name"
            {...limitProp("maxLength", limits?.passkeyNameChars)}
            className={fieldClass + " min-w-40 flex-1"}
          >
            <Label className={labelClass}>{m.security.passkeyNameLabel}</Label>
            <Input
              className={inputClass + " w-full min-w-0"}
              placeholder={m.security.passkeyNamePlaceholder}
            />
          </TextField>
          <Button
            type="submit"
            isDisabled={pending}
            className={primaryButtonClass + " flex shrink-0 items-center gap-1.5 whitespace-nowrap"}
          >
            <KeyIcon size={16} aria-hidden="true" />
            {pending
              ? transport.kind === "handoff"
                ? m.passkeyWaitingBrowser
                : m.passkeyWaiting
              : m.security.addPasskey}
          </Button>
        </Form>
      )}
    </section>
  );
}

function PasskeyRow({ passkey, change }: { passkey: Passkey; change: Change }) {
  const dateFormat = useDateFormat(DATE);
  const m = useMessages();
  const limits = useLimits();
  const client = useAspenClient();
  const withReauth = useReauth();
  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(passkey.name);
  useUnsavedChanges(renaming && draft !== passkey.name);
  const added = format(m.security.passkeyAdded, {
    date: dateFormat.format(new Date(passkey.createdAt)),
  });
  const used =
    passkey.lastUsedAt == null
      ? null
      : format(m.security.passkeyLastUsed, {
          date: dateFormat.format(new Date(passkey.lastUsedAt)),
        });
  if (renaming) {
    return (
      <li>
        <Form
          className="flex flex-wrap items-end gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            const name = formString(new FormData(event.currentTarget), "name");
            setRenaming(false);
            void change(async () => {
              await api.renamePasskey(client, passkey.id, name);
              return null;
            });
          }}
        >
          <TextField
            name="name"
            defaultValue={passkey.name}
            onChange={setDraft}
            {...limitProp("maxLength", limits?.passkeyNameChars)}
            autoFocus
            aria-label={m.security.passkeyNameLabel}
            className={fieldClass + " flex-1"}
          >
            <Input className={inputClass} />
          </TextField>
          <Button type="submit" className={secondaryButtonClass}>
            {m.security.save}
          </Button>
          <Button
            onPress={() => {
              setRenaming(false);
            }}
            className={secondaryButtonClass}
          >
            {m.security.cancel}
          </Button>
        </Form>
      </li>
    );
  }
  return (
    <li className="flex items-center justify-between gap-2 rounded-md bg-surface px-3 py-2">
      <div className="min-w-0">
        <p className="truncate text-sm font-medium">{passkey.name}</p>
        <p className="text-xs text-ink-muted">{used === null ? added : `${added}, ${used}`}</p>
      </div>
      <div className="flex shrink-0 gap-1">
        <Button
          aria-label={`${m.security.rename} ${passkey.name}`}
          onPress={() => {
            setDraft(passkey.name);
            setRenaming(true);
          }}
          className={secondaryButtonClass}
        >
          <PencilSimpleIcon size={14} aria-hidden="true" />
        </Button>
        <Button
          aria-label={`${m.security.remove} ${passkey.name}`}
          onPress={() => {
            void change(async () => {
              await withReauth(() => api.removePasskey(client, passkey.id));
              return null;
            });
          }}
          className={secondaryButtonClass + " text-danger"}
        >
          <TrashIcon size={14} aria-hidden="true" />
        </Button>
      </div>
    </li>
  );
}

/**
 * The identity providers linked to the account, each unlinked after verifying again (refused
 * when it is the account's only way in), and a way to link each other the server offers. A link
 * is made in the system browser in the apps, which then say so here; the web client goes to the
 * provider in this tab and says so where it returns (`ProviderReturn`).
 */
function IdentitySection({ settings, change }: { settings: api.SecuritySettings; change: Change }) {
  const m = useMessages();
  const withReauth = useReauth();
  const runProvider = useProviderFlow();
  const offered = useIdentityProviders();
  const linked = api.linkedIdentities(settings);
  const [pending, setPending] = useState<string | null>(null);
  const unlinked = offered.filter((p) => !linked.some((identity) => identity.provider === p.id));
  if (linked.length === 0 && offered.length === 0) {
    return null;
  }
  return (
    <section
      aria-labelledby="security-identities"
      className={planeClass}
      {...settingAnchor("user.security.identities")}
    >
      <SectionHeading id="security-identities">{m.security.identitiesHeading}</SectionHeading>
      <p className={hintClass}>{m.security.identitiesHint}</p>
      {linked.length === 0 ? (
        <p className="text-sm">{m.security.noIdentities}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {linked.map((identity) => (
            <IdentityRow key={identity.id} identity={identity} change={change} />
          ))}
        </ul>
      )}
      {unlinked.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {unlinked.map((provider) => (
            <Button
              key={provider.id}
              isDisabled={pending !== null}
              onPress={() => {
                setPending(provider.id);
                void change(async () => {
                  const done = await withReauth(() => runProvider(provider, "link"));
                  if (done?.outcome === "linked") {
                    toast(
                      format(m.identityProviders.linked, {
                        provider: done.identity.providerName,
                      }),
                    );
                  }
                  return null;
                }).finally(() => {
                  setPending(null);
                });
              }}
              className={secondaryButtonClass}
            >
              {pending === provider.id
                ? m.passkeyWaitingBrowser
                : format(m.security.link, { provider: provider.name })}
            </Button>
          ))}
        </div>
      )}
    </section>
  );
}

function IdentityRow({ identity, change }: { identity: LinkedIdentity; change: Change }) {
  const dateFormat = useDateFormat(DATE);
  const m = useMessages();
  const client = useAspenClient();
  const withReauth = useReauth();
  const added = format(m.security.identityLinked, {
    date: dateFormat.format(new Date(identity.createdAt)),
  });
  const used =
    identity.lastUsedAt == null
      ? null
      : format(m.security.identityLastUsed, {
          date: dateFormat.format(new Date(identity.lastUsedAt)),
        });
  const unlink = format(m.security.unlinkLabel, { provider: identity.providerName });
  return (
    <li className="flex items-center justify-between gap-2 rounded-md bg-surface px-3 py-2">
      <div className="min-w-0">
        <p className="truncate text-sm font-medium">{identity.providerName}</p>
        <p className="text-xs text-ink-muted">{used === null ? added : `${added}, ${used}`}</p>
      </div>
      <Tooltip text={unlink}>
        <Button
          aria-label={unlink}
          onPress={() => {
            void change(async () => {
              await withReauth(() => api.unlinkIdentity(client, identity.id));
              return null;
            });
          }}
          className={secondaryButtonClass + " shrink-0 text-danger"}
        >
          <LinkBreakIcon size={14} aria-hidden="true" />
        </Button>
      </Tooltip>
    </li>
  );
}

/** Signing a phone in from this computer, or a computer in from this phone, by a QR code. */
function OtherDevicesSection() {
  const m = useMessages();
  return (
    <section
      aria-labelledby="security-devices"
      className={planeClass}
      {...settingAnchor("user.security.devices")}
    >
      <SectionHeading id="security-devices">{m.deviceLink.heading}</SectionHeading>
      <p className={hintClass}>
        {detectShell() === "mobile" ? m.deviceLink.sectionHintPhone : m.deviceLink.sectionHint}
      </p>
      <OtherDeviceSignIn
        className={secondaryButtonClass + " flex items-center gap-1.5 self-start"}
      />
    </section>
  );
}

/** Ending every other sign-in of the account, for someone who fears another device has it. */
function SignOutEverywhereSection() {
  const m = useMessages();
  const client = useAspenClient();
  const withReauth = useReauth();
  const [pending, setPending] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  return (
    <section
      aria-labelledby="security-sign-ins"
      className={planeClass}
      {...settingAnchor("user.security.signIns")}
    >
      <SectionHeading id="security-sign-ins">{m.security.signInsHeading}</SectionHeading>
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm">{done ? m.security.signedOutElsewhere : m.security.signInsHint}</p>
        <Button
          isDisabled={pending}
          onPress={() => {
            setPending(true);
            setError(null);
            // `withReauth` answers `undefined` when the user declines to verify.
            withReauth(async () => {
              await api.endOtherSignIns(client);
              return true;
            })
              .then((ended) => {
                if (ended === true) {
                  setDone(true);
                }
              })
              .catch((e: unknown) => {
                setError(errorText(e));
              })
              .finally(() => {
                setPending(false);
              });
          }}
          className={secondaryButtonClass + " shrink-0 text-danger"}
        >
          {m.security.signOutEverywhere}
        </Button>
      </div>
      {error !== null && (
        <p role="alert" className={alertClass}>
          {error}
        </p>
      )}
    </section>
  );
}

/** Deleting the account, last and in the danger colour, after saying what it does. */
function DeleteAccountSection() {
  const m = useMessages();
  return (
    <section
      aria-labelledby="security-delete-account"
      className={planeClass}
      {...settingAnchor("user.security.deleteAccount")}
    >
      <SectionHeading id="security-delete-account">
        {m.security.deleteAccountHeading}
      </SectionHeading>
      <div className="flex items-center justify-between gap-2">
        <p className="text-sm">{m.security.deleteAccountHint}</p>
        <DeleteAccountButton className={secondaryButtonClass + " shrink-0 text-danger"} />
      </div>
    </section>
  );
}

function RecoverySection({ settings, change }: { settings: api.SecuritySettings; change: Change }) {
  const m = useMessages();
  const client = useAspenClient();
  const withReauth = useReauth();
  return (
    <section
      aria-labelledby="security-recovery"
      className={planeClass}
      {...settingAnchor("user.security.recovery")}
    >
      <SectionHeading id="security-recovery">{m.security.recoveryHeading}</SectionHeading>
      {settings.twoFactorEnabled ? (
        <div className="flex items-center justify-between gap-2">
          <p className="text-sm">
            {format(m.security.recoveryRemaining, {
              count: settings.recoveryCodesRemaining,
            })}
          </p>
          <Button
            onPress={() => {
              void change(() => withReauth(() => api.regenerateRecoveryCodes(client)));
            }}
            className={secondaryButtonClass}
          >
            {m.security.regenerate}
          </Button>
        </div>
      ) : (
        <p className={hintClass}>{m.security.recoveryOff}</p>
      )}
    </section>
  );
}
