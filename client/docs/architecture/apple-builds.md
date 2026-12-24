# Apple builds in CI

CI builds the iOS app and the macOS desktop app on GitHub's Apple Silicon macOS runners: the iOS app
on `xcode-27`, the image with Xcode 27, whose iOS 27 SDK the app is built against, and the desktop
app and WebRTC on `macos-26`. A pull request's builds are unsigned. A push to `main` also signs
both: the desktop app's dmgs with the Developer ID Application identity, sent to Apple to be
notarized and stapled once Apple accepts them, and the iOS app for the App Store, which can be sent
to TestFlight.

## Where it lives

| Part                                          | Code                                                                                               |
| --------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| The jobs                                      | `desktop-macos`, `desktop-macos-signed`, `ios`, and `ios-testflight` in `.github/workflows/ci.yml` |
| Stapling the notarized dmgs                   | `.github/workflows/notarized-dmg.yml`                                                              |
| Signing the dmg                               | `mac` in `packages/desktop/electron-builder.signed.mjs`                                            |
| What a signature of ours must be              | `packages/desktop/build/developer-id.req`                                                          |
| Which files of the app get signatures         | `packages/desktop/scripts/sign-mac.mjs`, and `mac.signIgnore` in `electron-builder.yml`            |
| Archiving, signing, and uploading the iOS app | `packages/mobile/ios/scripts/app_store.py`                                                         |

## The jobs

| Job                    | Runs on   | What it does                                                                                                                                                                                                                                                                                                                                                                                     |
| ---------------------- | --------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `desktop-macos`        | every run | The OBS Project's macOS release files fetched, and the capture helper's clippy and tests on macOS against them. On a pull request, also unsigned dmgs, kept as an artifact                                                                                                                                                                                                                       |
| `desktop-macos-signed` | `main`    | Apps and dmgs signed, then checked: each app's architecture, a universal capture helper, the identity, the hardened runtime and a timestamp on the app and the capture helper, the OBS Project's valid signature on each of its files, and the identity and a timestamp on each dmg. The dmgs are then sent to the notary service and kept, with their submissions, as `desktop-macos-unstapled` |
| `ios`                  | every run | The call engine built for the simulator and for devices on the WebRTC framework from `webrtc-ios` (`docs/development/webrtc-build.md`), its Swift bindings checked (`voice_client/bindings-check/swift.sh`), the app and its UI tests built for the simulator with the engine in, unsigned, and `check_webpush.sh`                                                                               |
| `ios-testflight`       | `main`    | The engine built again on that framework, then an App Store build, sent to App Store Connect while `TESTFLIGHT_UPLOAD` is `true`; otherwise its `.ipa` is kept as an artifact                                                                                                                                                                                                                    |

The UI tests themselves are not run, nor the call engine's call on the simulator
(`scripts/check_mobile_call.py --platform ios`): both need a whole deployment (`ios-app.md`), and
these runners have no Docker to run one in.

There are two dmgs, `Aspen-<version>-arm64.dmg` for Apple Silicon and `Aspen-<version>-x64.dmg` for
Intel, both built on the Apple Silicon runner. **Why not one universal app:** every download would
carry both architectures' Electron, about twice the size. The capture helper is small, so it is one
universal binary that both apps carry (`scripts/build-native.mjs`); the OBS files it links are not,
so each dmg carries its own architecture's
(`screen-sharing-and-game-capture/building-the-helper.md`).

## Notarization

The dmgs are notarized without CI waiting. **Why:** Apple's notary service usually answers within
minutes, but it holds a new team's first submissions for hours or days, and a job cannot wait that
long.

`desktop-macos-signed` signs each dmg itself, with a timestamp (electron-builder's own signing of a
dmg asks for none), because the service finds a dmg's ticket by its signature. It sends each one
with `notarytool submit` and keeps the dmgs with `submissions.json`, their submission ids.

`notarized-dmg.yml` runs every half hour, and can be started by hand. It looks only at the newest
`desktop-macos-unstapled` made by a `push` to this repository's `main` running its own `ci.yml`: a
pull request's run uses the pull request's `ci.yml`, which can upload an artifact of that name, and
a fork's `main` has the same branch name. It takes only the dmgs `submissions.json` names, and only
once each, and the app inside it, meets `packages/desktop/build/developer-id.req`, a Developer ID
Application certificate of team `L2GS25U79G`, since a dmg someone else signed and notarized would
staple and pass Gatekeeper just the same. Then it asks the service about each submission:

- **Accepted:** it staples each dmg, checks the ticket and what Gatekeeper says of the dmg and of
  the app inside it, and keeps the dmgs as `desktop-macos-notarized-<CI run id>`.
- **Still in progress:** it does nothing until its next run.
- **Refused:** it keeps the service's logs as `desktop-macos-notary-refused-<CI run id>` and fails.

Either artifact ends the asking for that CI run. A newer push to `main` leaves the older run's dmgs
unstapled.

Only the dmg carries a ticket, not the app inside it. Once the app is copied out, Gatekeeper fetches
its ticket from Apple the first time it opens, which needs the Mac to be online. Stapling the app as
well would take a second round with the notary service, the app's before the dmg's.

## Secrets and variables

The signing jobs take their secrets from the GitHub Environment `apple-signing`, which only `main`
may use. **Why:** a pull request's code is not reviewed when it runs, and whatever is signed carries
the publisher's name.

| Secret                                                                  | What it holds                                                                                                                                                                                             |
| ----------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `APPLE_API_KEY`                                                         | An App Store Connect API key's `.p8` file, with the Developer role. It notarizes the dmgs and uploads to TestFlight                                                                                       |
| `APPLE_API_KEY_ID`, `APPLE_API_ISSUER`                                  | That key's ID and its issuer's                                                                                                                                                                            |
| `MAC_CERT_P12`, `MAC_CERT_PASSWORD`                                     | The Developer ID Application certificate and its key as a base64 `.p12`, and the file's password                                                                                                          |
| `IOS_CERT_P12`, `IOS_CERT_PASSWORD`                                     | The Apple Distribution certificate and its key in the same form                                                                                                                                           |
| `IOS_PROFILE_APP`, `IOS_PROFILE_NOTIFICATIONS`, `IOS_PROFILE_BROADCAST` | The App Store provisioning profiles for `com.aspen-chat.client`, `com.aspen-chat.client.notifications`, and `com.aspen-chat.client.broadcast`, base64, each made with that Apple Distribution certificate |

Two repository variables, which are not secret:

| Variable            | Effect                                                                                                    |
| ------------------- | --------------------------------------------------------------------------------------------------------- |
| `TESTFLIGHT_UPLOAD` | `true` sends each `main` build to App Store Connect. Anything else exports the signed `.ipa` and keeps it |
| `ASPEN_PUSH_RELAY`  | The relay the iOS build names (`spec/push.md`). Unset, the project's own, `https://notify.aspen-chat.com` |

When the Apple Distribution certificate is renewed, the three profiles must be made again with the
new one, and its secrets and theirs replaced. `app_store.py` names the profile that has expired or
lacks the identity's certificate. A profile also fixes the capabilities its App ID had when it was
made: when the app gains an entitlement (Declared Age Range, for the age gate), the capability is
turned on for the App ID in the developer portal, the profile made again, and its secret replaced,
or the archive fails saying the profile does not include it.

Each App ID has the capabilities its target's entitlements file asks for, and no others:

| App ID                                | Capabilities                                                                       | Entitlements file                                                    |
| ------------------------------------- | ---------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `com.aspen-chat.client`               | Push Notifications, App Groups (`group.com.aspen-chat.client`), Declared Age Range | `App/App/App.entitlements`                                           |
| `com.aspen-chat.client.notifications` | none                                                                               | `App/AspenNotificationService/AspenNotificationService.entitlements` |
| `com.aspen-chat.client.broadcast`     | App Groups (`group.com.aspen-chat.client`)                                         | `App/AspenBroadcast/AspenBroadcast.entitlements`                     |

The keychain access group the app and the notification service extension share
(`$(AppIdentifierPrefix)com.aspen-chat.client.push`) needs no capability: a group under the team's
own prefix is allowed to every App ID of the team.

## The iOS App Store build

`app_store.py` signs by hand. **Why not Xcode's automatic signing:** with an API key in CI,
automatic signing makes a new development certificate on every run, and an account may hold only a
few.

What it does:

1. It reads each profile, checks that it is an App Store profile of team `L2GS25U79G`, for one of
   the three bundles, and not expired, and installs it.
2. It imports the `.p12` into a keychain of its own, deleted at the end. Without `--certificate` it
   uses the identities already in the keychains, for archiving from a Mac where they are.
3. It archives the `App` scheme. A generated xcconfig gives each target the profile of its own
   bundle id (`ASPEN_PROFILE_<bundle id as an identifier>`). A setting on the command line would
   give every target the same profile, Swift packages included, which take none.
4. It exports for `app-store-connect`, uploading with the API key when given `--upload`.

The build number is `<run number>.<attempt>`, so each upload of a version is greater than the last.
Each extension's `Info.plist` carries the app's version and build number: App Store Connect refuses
an app whose extensions' differ.

The app's `Info.plist` answers App Store Connect's export compliance question
(`ITSAppUsesNonExemptEncryption`, false), so builds go to TestFlight without being asked. The app's
encryption is exempt because Aspen's source code, its encryption included, is open source and
publicly available. That holds for any encryption Aspen adds later, as long as its source stays
public.
