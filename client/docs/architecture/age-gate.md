# The age gate

Aspen is for adults, and has no child safety features. Before anything else of the app shows, every
client (the web client, the desktop app, and the iOS and Android apps) decides whether its person is
18 or older, and if not, shows only:

> You must be 18 or older to use Aspen.

That refusal is a modal with no buttons, which neither Escape nor a press outside closes, over a
page with nothing behind it.

The sign-in, create-account, and identity-provider screens, among them the screen an invite link
opens on signed out (sign-in, or create account for a registration invite), say at their foot, above
the deployment's Privacy Policy and Terms of Use where they are linked:

> Aspen does not have any child safety features. Children and minors should not be allowed to use
> Aspen under any circumstance.

## Where it lives

| Part                | Where                                                                                                |
| ------------------- | ---------------------------------------------------------------------------------------------------- |
| The gate            | `AgeGate` (`src/features/layout/AgeGate.tsx`), around `App` in `main.tsx`                            |
| The device's signal | `canAskAge`, `deviceAgeSignal` (`src/api/ageGate.ts`)                                                |
| The person's answer | `storedAgeAnswer`, `storeAgeAnswer` (`src/api/ageGate.ts`)                                           |
| The decision        | `ageGateAfter` (`src/api/ageGate.ts`); the GPUI client's `age_gate` (`client/gpui/core`)             |
| The notice          | `ChildSafetyNotice` (`src/features/auth/`), in `RootLayout`'s signed-out screen and `ProviderReturn` |
| iOS                 | `AspenAgePlugin.swift` (`packages/mobile/ios/App/App`), Declared Age Range                           |
| Android             | `AspenAgePlugin.java` (`packages/mobile/android`, package `age`), Play Age Signals                   |

## What decides it

The device is asked first, each time the app starts, and its answer outweighs whatever the person
answered before:

1. **The device's age signal** (`deviceAgeSignal`), on the mobile apps alone, is `minor` when the
   age range it gives has a lower bound below 18 or none, `adult` when its lower bound is 18 or
   above, and `none` when it gives no range. `minor` closes the app for this launch, `adult` opens
   it, and `none` leaves it to the person's answer.
   - **iOS** asks Declared Age Range (`requestAgeRange`, iOS 26 and later) for a range with one
     gate, 18, wherever the person is, so everyone is shown the system's sheet asking them to share
     it. The range below the gate has no lower bound. Declining to share, an iOS older than 26, and
     any failure are `none`. The sheet is not timed: it waits for the person.
   - **Android** asks Play Age Signals (`com.google.android.play:age-signals`), judging the band by
     `ageLower`. Play answers with a band only where the law has it, and only for a user who shares
     one; everywhere else, an app not installed from Play, and any failure, are `none`.
   - The web client and the desktop app cannot ask, and are always `none`.
2. **The person's answer** (`storedAgeAnswer`), kept in the install's `localStorage`, which belongs
   to the install and not to an account, so every account on it shares one answer. Nothing of it is
   sent to a deployment.
   - `aspen.over18` is `yes` once they answered "Yes"; they are not asked again.
   - `aspen.notOver18` is the instant (ISO 8601) they answered "No". Within three days of it
     (`NOT_OVER_18_MS`) the app shows only the refusal, without asking, and it outweighs a `yes`
     kept beside it. Once three days have passed they are asked again. An instant after now (the
     clock set back) is within the window; one that cannot be read is replaced by now, so it holds
     for three days rather than lifting at once or holding for ever.
   - With neither, the app asks "Are you 18 or older?" in a modal with "Yes" and "No", which neither
     Escape nor a press outside closes. "Yes" keeps `yes`, drops any `notOver18`, and opens the app;
     "No" keeps the instant, drops any `yes`, and turns the modal into the refusal.
   - Where storage refuses to keep anything, the question is asked at every launch.

## What a build needs

- iOS: the `com.apple.developer.declared-age-range` entitlement (`App.entitlements`), so the App ID
  and its provisioning profiles need the Declared Age Range capability.
- Android: nothing in the Play Console; Play Age Signals answers apps installed from Play.

## Testing it

`spec/age_gate_vectors.json` holds the decision, what answering keeps, the storage keys, and the
three days; `ageGate.test.ts` and the GPUI client's `age_gate` tests both run it, so the two clients
decide alike.

`e2e/ageGate.spec.ts` drives the question, both answers, the three days, and the notice on each
screen in the web client. Every other spec starts as an install that answered "Yes" (`storageState`
in `playwright.config.ts`, which `e2e/warm.ts` uses too).

Apple supports Declared Age Range only on devices; on a simulator it leaves the app waiting. A
simulator build never calls it, and answers from the launch argument `-AspenAgeCheck`: `minor`,
`adult`, or `none`; without it, `adult`, so the other UI tests start at the app. Devices never read
it. The UI test `testShowsOnlyTheRefusalToAMinor` launches with `minor`.

The real check is tried on a device running iOS 26 or later, signed in to a Sandbox Apple Account in
Settings → Developer → Sandbox Testing alone, whose Age Assurance page sets the region and the age
range the system answers with.

On Android, an emulator's app is not installed from Play, so its signal is `none` and the question
is asked. The device tests (`AspenCallPluginTest`) drive the call plugin by script run in the page,
which the question does not stop.
