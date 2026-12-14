import { Capacitor, registerPlugin } from "@capacitor/core";

/**
 * What the device says of its user's age: `minor` when the age range it gives starts below 18,
 * `adult` when it starts at 18 or above, and `none` when it gives none.
 */
export type AgeSignal = "adult" | "minor" | "none";

/**
 * The mobile apps' native side of the age check (`AspenAgePlugin`, in each), through Declared
 * Age Range on iOS and Play Age Signals on Android. The answer is never stored, here or anywhere
 * else.
 */
interface AspenAgePlugin {
  check(): Promise<{ signal: AgeSignal }>;
}

const AspenAge = registerPlugin<AspenAgePlugin>("AspenAge");

/** Whether this app can ask its device for its user's age: only the mobile apps can. */
export function canAskAge(): boolean {
  return Capacitor.isNativePlatform() && Capacitor.isPluginAvailable("AspenAge");
}

/** The one answer of this launch, so the device is asked once however many times it is wanted. */
let asked: Promise<AgeSignal> | null = null;

/**
 * What the device says of its user's age, asked once each time the app starts. A failure, or an
 * answer this build does not know, is `none`, which leaves the question to the person.
 */
export function deviceAgeSignal(): Promise<AgeSignal> {
  asked ??= AspenAge.check().then(
    ({ signal }) => (signal === "adult" || signal === "minor" ? signal : "none"),
    () => "none",
  );
  return asked;
}

/** Where this install keeps that its person said they are 18 or older. */
export const OVER_18_KEY = "aspen.over18";
/** Where this install keeps when its person said they are not, as an ISO 8601 instant. */
export const NOT_OVER_18_KEY = "aspen.notOver18";

/** How long a "No" keeps the app closed before the question is asked again: three days. */
export const NOT_OVER_18_MS = 3 * 24 * 60 * 60 * 1000;

/**
 * What this install's person answered "Are you 18 or older?", as it stands at `now`: `adult`
 * once they said yes, `blocked` within `NOT_OVER_18_MS` of when they said no, and `null` when
 * the question is to be asked. A "No" outweighs a "Yes" kept beside it. A "No" dated after `now`
 * (the clock was set back) is still within its window, and one whose date cannot be read is
 * dated `now` afresh, so it holds for the window rather than lifting or holding for ever.
 */
export function storedAgeAnswer(now: Date): "adult" | "blocked" | null {
  let notOver18: string | null;
  let over18: string | null;
  try {
    notOver18 = window.localStorage.getItem(NOT_OVER_18_KEY);
    over18 = window.localStorage.getItem(OVER_18_KEY);
  } catch {
    return null;
  }
  if (notOver18 !== null) {
    const said = Date.parse(notOver18);
    if (Number.isNaN(said)) {
      store(NOT_OVER_18_KEY, now.toISOString());
      return "blocked";
    }
    if (now.getTime() - said < NOT_OVER_18_MS) {
      return "blocked";
    }
  }
  return over18 === "yes" ? "adult" : null;
}

/**
 * What the age gate does once the device has answered: its signal first, which leaves what was
 * answered unread unless it gives none, then the kept answer (`storedAgeAnswer`), and the question
 * where there is none.
 */
export function ageGateAfter(signal: AgeSignal, now: Date): "open" | "asking" | "blocked" {
  switch (signal) {
    case "minor":
      return "blocked";
    case "adult":
      return "open";
    case "none":
      switch (storedAgeAnswer(now)) {
        case "adult":
          return "open";
        case "blocked":
          return "blocked";
        case null:
          return "asking";
      }
  }
}

/** Keeps the person's answer for this install. */
export function storeAgeAnswer(over18: boolean, now: Date): void {
  if (over18) {
    store(OVER_18_KEY, "yes");
    remove(NOT_OVER_18_KEY);
  } else {
    store(NOT_OVER_18_KEY, now.toISOString());
    remove(OVER_18_KEY);
  }
}

// Storage refused (a private window that allows none) keeps nothing: the question is asked again
// next time, which never lets anyone in who answered no.
function store(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Nothing to keep it in.
  }
}

function remove(key: string): void {
  try {
    window.localStorage.removeItem(key);
  } catch {
    // Nothing kept to remove.
  }
}
