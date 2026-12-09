# Aspen client — agent instructions

This directory is a pnpm workspace containing the cross-platform Aspen client. The root `AGENTS.md`
applies here in full (comments describe the current code and say only what it cannot, seek
clarification, do not commit to `main`). The rules below are specific to the client.

## Layout and dependency direction

```
packages/protocol   generated types + HTTP/session client + event stream   (no UI, no React)
packages/app        React + React Aria UI                                  (depends on protocol)
packages/desktop    Electron main/preload                                  (loads app's build; imports nothing from app)
packages/mobile     Capacitor config                                       (wraps app's build)
```

`protocol` must stay free of React and of any platform API so it can be unit-tested in Node and
reused by any shell. `app` must stay free of Node and Electron APIs: it is a web page, and in
Electron it runs sandboxed with `contextIsolation`. Anything the page needs from the host goes
through the preload bridge (`window.aspenDesktop`), whose shape is declared in
`packages/app/src/vite-env.d.ts`.

## Icons

Every icon the apps ship is drawn by `scripts/export_icons.py` from one definition of the canopy
mark, in two levels of detail: full (bark marks, fine gaps between the leaves) from 64 pixels up,
and small (no bark marks, a darker and thicker trunk, wider gaps) below, since fine detail turns to
mud at favicon sizes. The gaps are cut out rather than painted, so the mark sits on any background.
Wherever an icon may be transparent (favicons, the desktop icons, Android's legacy launcher icons)
it is the bare mark, its trunk a shade darker so it shows on a light panel too; where the platform
needs a solid one (the iPhone's home screen, Android's adaptive icon and splash, macOS's Dock) the
mark sits on charcoal, since a pale tile swallows the pale trunk. It writes the brand art (`brand/`:
the mark, the icon tile, and the wordmark side by side and stacked, each for light and dark
grounds), the web client's `favicon.svg`, `favicon.ico`, `apple-touch-icon.png`, and
`open-graph.png` (the link preview picture of a deployment without an icon; `packages/app/public/`),
the desktop app's icons (`packages/desktop/build/`: sized PNGs for Linux, which also give the window
its icon there, an `.ico` for Windows, and a 1024 PNG on macOS's icon grid, from which
electron-builder makes the `.icns`), the Android launcher icons (legacy, round, and adaptive, with a
monochrome layer for themed icons), the status bar icon `ic_stat_aspen` that push notifications use,
the splash images, the favicon inlined in the server's passkey page, and the line mark
(`brand/aspen-mark-line.svg`: the same leaves and trunk traced in black strokes, no fill or bark)
that sits in the middle of every QR code. Change the mark there and run it again; never edit its
outputs by hand. It needs `rsvg-convert` and ImageMagick's `magick`.

## The server contract is generated, never hand-written

`packages/protocol/src/generated/` is produced by `pnpm codegen` from `../openapi.yaml` and
`../event_schema.json`, which the server produces with `cargo run -- --gen-openapi-schema`, from
`../voice_signal_schema.json` (the voice server's `--gen-signal-schema`), and from
`../call_bridge_schema.json` (the mobile call engine's snapshot,
`cargo run -p voice_client --bin call-bridge-schema`). Do not edit generated files, do not declare
server types by hand, and do not build a request URL as a string. Use the typed openapi-fetch client
(`client.api.GET("/api/v1/channels/{channel}", …)`) so a server-side change surfaces as a compile
error here.

When the server API changes, run `pnpm codegen:regen` and fix whatever stops compiling.

## Architecture reference

How each client feature works is written up in `docs/architecture/`: one file per feature, or a
folder (`index.md` and a page per subtopic) for the larger ones. The reasons behind a design are
kept apart, in `design-notes.md` in the folder or `<feature>-design-notes.md` beside the file. Read
a feature's file or folder before working on it, and keep it describing the code as it stands in the
same commit, as with comments.

- [`about.md`](docs/architecture/about.md): About Aspen, opened from Settings (the deployment, every
  version, and the license), and the Open Source Attributions page and the build-time list of every
  package each part ships.
- [`age-gate.md`](docs/architecture/age-gate.md): closing the app to anyone under 18, by the
  device's age signal or by asking "Are you 18 or older?", what each answer keeps, and the notice on
  the sign-in screens.
- [`android-builds.md`](docs/architecture/android-builds.md): the Android app's build in CI, the APK
  it keeps, installing it, and its version.
- [`apple-builds.md`](docs/architecture/apple-builds.md): the iOS and macOS builds in CI, signing
  the dmg and notarizing it (stapled later by `notarized-dmg.yml`), the App Store build for
  TestFlight, and the secrets they need.
- [`accounts.md`](docs/architecture/accounts.md): several accounts on one install, each on any
  deployment: the setting, the account in front and those connected behind it, adding and signing
  out, and what is kept per account or once per device.
- [`administration.md`](docs/architecture/administration.md): the dashboard's tabs, the permissions
  each needs, directories, moderation log, growth charts, registration invites, identity providers,
  and foreign users' bans.
- [`background-and-tray.md`](docs/architecture/background-and-tray.md): the desktop app running
  without its window: the tray icon and its menu, hiding the window on closing, and opening at
  sign-in.
- [`blocking.md`](docs/architecture/blocking.md): blocks as store state, collapsed runs of blocked
  messages, blocked DMs, and blocks in calls.
- [`bots.md`](docs/architecture/bots.md): bot badges, developer mode and the ID wizard, the bots
  dialog, adding a bot, and slash commands in the message box.
- [`composer-and-drafts.md`](docs/architecture/composer-and-drafts.md): the message box's layout and
  keys, keeping the bottom edge, Jump to latest, drafts, and who is typing.
- [`context-menus.md`](docs/architecture/context-menus.md): right-click menus of messages, people,
  channels and DMs, categories, communities, and listed messages; when the browser's own menu is
  kept; opening from the keyboard; and passing right clicks on.
- [`custom-emoji.md`](docs/architecture/custom-emoji.md): a community's emoji in messages,
  completion, reactions, and the Emoji tab.
- [`deployments.md`](docs/architecture/deployments.md): the home and other deployments,
  `Deployments`, scopes, invites across deployments, protocol versions, blocks across deployments,
  and file transfers in calls.
- [`desktop-log.md`](docs/architecture/desktop-log.md): the desktop app's log file: where each
  platform keeps it, what it holds, and how it rolls at 512 KiB.
- [`desktop-updates.md`](docs/architecture/desktop-updates.md): releasing the client by a `client-v`
  tag, versions and tracks, the downloads site and what publishing refuses, the source archives
  offered beside the installer, the Windows app's updater, and turning it off.
- [`documents.md`](docs/architecture/documents.md): the deployment's Privacy Policy and Terms of
  Use: their pages, the links to them, rendering their Markdown, and the dashboard's editor.
- [`flatpak.md`](docs/architecture/flatpak.md): the desktop app's Flatpak: its manifest and
  permissions, building and signing it, the base app, and the desktop entry.
- [`fonts.md`](docs/architecture/fonts.md): Inclusive Sans and Intel One Mono, the bundled Noto
  fallbacks and their regional Han order, emoji, and the user's own fonts.
- [`ios-app.md`](docs/architecture/ios-app.md): the iOS project and its UI tests.
- [`message-list.md`](docs/architecture/message-list/index.md): how the message list scrolls itself
  on iOS, keeps what is in view still, renders pages, moves between messages by keyboard, reads out
  arrivals, what a row and the store hold in memory, and the tests that hold it to that.
- [`message-rendering.md`](docs/architecture/message-rendering/index.md): Markdown, code
  highlighting, spoilers, linkifying, attachments, inline images, and video cards.
- [`modals.md`](docs/architecture/modals.md): the overlay, frame, and title row every modal shares,
  the title row staying at the top while a modal scrolls, and the modals that fill a touch-only
  screen.
- [`new-release.md`](docs/architecture/new-release.md): telling a web client page it is of a release
  since replaced, the strip that offers to reload, and reloading when a part fails to load.
- [`notifications.md`](docs/architecture/notifications.md): notification levels, the chime, system
  notifications, and every sound the app plays.
- [`plugins.md`](docs/architecture/plugins/index.md): the plugin catalogue, annotations on messages
  and people, messages changed by plugins, plugins' accounts, the DM notice, the plugin settings in
  community settings and the dashboard, channels of a plugin's kind and their views' bridge, cards,
  and notices.
- [`polls.md`](docs/architecture/polls.md): poll records, votes, closing, and write-ins.
- [`preferences.md`](docs/architecture/preferences.md): `PreferenceStore`, device and account scope,
  audio devices, the desktop app's zoom and the phones' text sizes, the message text size and line
  spacing, contrast, and Settings.
- [`presence.md`](docs/architecture/presence.md): polling statuses and reporting activity.
- [`profiles-and-icons.md`](docs/architecture/profiles-and-icons.md): icon upload and cropping,
  profile fields, the profile card, and nicknames.
- [`push.md`](docs/architecture/push.md): waking phones: the app's subscriptions, Android's handler,
  and iOS's notification service extension.
- [`qr-codes.md`](docs/architecture/qr-codes.md): drawing codes with the line mark, saving them,
  invites' codes, the addresses links name, and the phone's scanner.
- [`rail-and-channel-list.md`](docs/architecture/rail-and-channel-list.md): drag-and-drop
  reordering, folders on the rail, and folded categories.
- [`reactions.md`](docs/architecture/reactions.md): reaction summaries, chips, and the reactions
  dialog.
- [`reports.md`](docs/architecture/reports.md): reporting messages, profiles, and nicknames, message
  links and their embeds, warnings, reviewing reports and their categories, and bans from the
  deployment.
- [`roles-and-permissions.md`](docs/architecture/roles-and-permissions.md): the client's permission
  resolver (kept in step with the server's through `spec/permission_vectors.json`), hidden controls,
  community settings, bans, access presets, member search, and pins.
- [`screen-sharing-and-game-capture.md`](docs/architecture/screen-sharing-and-game-capture/index.md):
  the desktop shell's libobs helper, Linux's application audio, the game capture dialog, and the
  screen picker.
- [`saved-and-activity.md`](docs/architecture/saved-and-activity.md): saved messages, the activity
  feed, its tabs and filters, marking read from it, and the rows and pages they share.
- [`search.md`](docs/architecture/search.md): message search across channels, communities, and
  deployments.
- [`settings-search.md`](docs/architecture/settings-search.md): finding a setting in Settings,
  community settings, and the dashboard, its indexes and anchors, and going to it and outlining it.
- [`sending-while-uploading.md`](docs/architecture/sending-while-uploading.md): the session's
  uploads, sending a message before its files arrive, the unsent messages at the foot of the list,
  taking one back, what the page's going loses, and a phone's native uploads in the background.
- [`sign-in.md`](docs/architecture/sign-in.md): the signed-out screens, the server each shell signs
  in to, passkey ceremonies and their hand-off to the system browser, signing in from another device
  by a QR code or a typed code, and identity providers: their flows, the web client's return page,
  new accounts, links, and verifying again through them.
- [`tagging.md`](docs/architecture/tagging.md): rendering tags, completing them in the message box,
  and mention counts.
- [`threads-and-dms.md`](docs/architecture/threads-and-dms.md): threads, following them, echoes, DMs
  and group DMs, the DM list, and the system account's DM.
- [`title-bar.md`](docs/architecture/title-bar.md): the page's title in every shell, and the desktop
  app's title bar in the rail's colour: the hidden system title bar, the strip, dragging, the
  buttons' colours, and keeping the system's on Linux.
- [`unread-and-muting.md`](docs/architecture/unread-and-muting.md): read states, unread marks,
  marking read, the New Messages line, and muting.
- [`voice.md`](docs/architecture/voice/index.md): `VoiceCall`: joining, media, screens and cameras,
  call state, per-person volume, the call screen, DM calls and rings, and moderation.

## Talking to the server

- Every request goes through `AspenClient` (`packages/protocol/src/http.ts`). It attaches the bearer
  token, refreshes the session token before it expires and on a `401`, and replays the request once.
  Do not call `fetch` directly for API traffic.
- A server that requires two-factor sign-in answers every request of an account without a second
  factor with `twoFactorEnrollmentRequired`. `AspenClient` notices it on any response and flags the
  session (`twoFactorEnrollmentRequired`), and the root layout then shows the enrollment screen
  instead of the app until a factor is added and its recovery codes have been dismissed
  (`markEnrolled`). A server that requires a verified email address does the same with
  `emailVerificationRequired` (and an event stream close of 4428): the session is flagged
  (`emailVerificationRequired`) and the root layout shows the verification screen until the address
  is verified (`markEmailVerified`). Security changes the server says need a fresh verification go
  through `useReauth()` (`src/features/security/reauthContext.ts`), which asks the user to confirm
  it's them and tries once more, and resolves to `undefined` when they decline, so an action that
  has no result of its own returns one to tell success apart. Sign-in and security (`SecurityPanel`)
  changes the password too (`PUT /users/@me/password`, which signs out every other session), for
  users of this deployment only. A form that marks a field invalid clears that error as soon as the
  field is edited, since an invalid React Aria field blocks the form's next submission.
- Every endpoint is rate limited and may answer `429` `rateLimited` with `Retry-After`.
  `AspenClient` retries a read once when the wait is at most `RATE_LIMIT_RETRY_MAX_MS`; a refused
  write, or a longer wait, reaches the caller as an `ApiProblemError` whose localized text says to
  slow down. Code that polls must stay well inside the server's built-in limits
  (`server/app/src/rate_limits.toml`), as presence polling does.
- Errors are RFC 9457 Problems. Branch on `problem.code`, never on `title` or `detail`, which are
  localized prose for display. `unwrap()` converts a failed openapi-fetch result into an
  `ApiProblemError` for callers that prefer exceptions.
- The event stream (`packages/protocol/src/events.ts`) authenticates with an `identify` first frame,
  tracks the sequence of the last event it delivered, and asks the server to resume from it on
  reconnect. When it reports `onResyncRequired`, the server could not replay the gap: throw away
  cached state and re-bootstrap from REST before applying further events. The `ready` frame also
  says what the replay could not vouch for: `replayComplete: false` (the catch-up left out events
  the database's reading would have shown) or a `replayedSince` later than the bootstrap began (the
  retained window was shorter than a minute) each make `AspenSync` read its state again, and
  `catchUpFollows` promises a `caughtUp` frame after the replay, on which the sync goes live, so no
  window is read while the replay is still arriving. A server without those fields is treated as one
  whose replay was whole. Supply `authenticate` from `AspenClient.freshSessionToken` so a rejected
  token is refreshed rather than retried.
- Whatever tries the server again after a failure waits a random time in a window that grows with
  each failure (`reconnectDelayMs`), and at least what the server asked, spread over as long again
  (`serverDelayMs`): the event stream after a drop, or after an `error` frame with
  `retryAfterSeconds` (a server too busy to take it, `serverBusy`), and `AspenSync` after a
  bootstrap fails for a reason that passes (no answer, `408`, `429`, `5xx`, honouring
  `Retry-After`). Never retry at a fixed interval or at once: when a server restarts, or an ISP's
  customers come back from an outage, every client would return at the same moment.
- Reads that accept `include` (community reads, the user's community list, message reads) return
  `{ data, included }` whether or not you asked for anything, and `included` holds the same record
  types the event stream carries, keyed by type (`channels`, `users`, ...). Pass
  `query: { include: ["channels", "members"] }`; the client serializes arrays comma separated
  because that is how the OpenAPI document declares them. Prefer one read with `include` over a
  fan-out of per-community or per-message requests. Every other list answers `{ data }`, never a
  bare array, and every list read past its first page, but for reads of messages placed by message
  ids and the dashboard's directories, answers `{ data, nextCursor }`: ask for the next page with
  `cursor`, and go by `nextCursor !== null`, never by a page's length (`useCursorPages` in
  `src/api/useCursorPages.ts` for a dialog's list, `useCursorLog` for one of the dashboard's,
  `RecordStore.listCursor` for a list the store holds). A channel's window of messages, read by
  `before`, `after`, and `around`, says its own ends as `moreBefore` and `moreAfter`, which
  `AspenSync` makes the window's `hasOlder` and `atLatest`; only for a deployment that sends neither
  does it go by a page's length (`moreByPageLength` in `sync.ts`).
- Server state lives in `RecordStore` (`packages/protocol/src/store.ts`), a normalized cache keyed
  by record type and id, kept current by `AspenSync` (`sync.ts`): REST bootstrap first, then the
  event stream, whose replay window covers the gap. Components read the store through the hooks in
  `src/api/hooks.ts`, each subscribed to one store topic; never copy server records into component
  state or fetch them with `client.api` directly from a component. New reads and writes go in
  `AspenSync`, and new record types go in the store with their event handling. The store is bounded,
  as a client left running for weeks must be: it keeps the windows of the `KEPT_WINDOWS_MAX`
  channels shown most recently, never dropping one something shows, and of the messages no window
  holds (those arriving in channels not open, a dropped window's, those read one at a time) the
  `LOOSE_MESSAGES_MAX` newest, besides any something shows or that is unread and tags the caller. So
  a message's record may be gone whenever nothing subscribes to it: whatever shows a message by id
  reads it on demand (`useMessageOnDemand`), and a new map keyed by message, channel, or user says
  what removes its entries.
- A REST response never overwrites a record the stream touched while the request was in flight. The
  server publishes events before it commits, so a response's snapshot can predate an event the
  client already applied, and nothing on the response can say which events it reflects. A write's
  response only fills in a record the stream has not delivered yet; updates to existing records are
  left to their events entirely. A read's response is installed record by record: `RecordStore`
  keeps when an event last changed each record and which messages events removed, every read
  installer takes the time its request was sent (`since`) and keeps the held record when the stream
  touched it at or after that, and a window read at the latest keeps the messages that arrived while
  it was in flight. A new read passes `since` like the rest; a new record type gets a touch time,
  and a tombstone if events can remove it. The one place a read installs without `since` is the
  bootstrap, whose events are held and applied after it lands.
- Counts the client keeps up by events are idempotent under replay. Every new connection replays the
  stream's last minute over a bootstrap that already reflects it, and a resume replays what was
  missed, so a count that adds one per event double-counts unless the event carries the total (poll
  results, thread reply counts) or the client can tell a repeat (a message id at or before the read
  state's `lastMessage` was already counted). When the server can send the total, ask for it rather
  than counting.
- Motion. Every animation and transition takes its duration from the tokens in `styles.css`
  (`--motion-fast`, `--motion-base`, `--motion-slow`, `--motion-highlight`), which scale with the
  account preference `MOTION_SPEED` (`look.motionSpeed`, 0 for off to 2 for twice as fast, set by
  `MotionSpeedSlider` in Settings, Appearance): `useFollowMotionSpeed` writes `--motion-scale` on
  `<html>`, and `data-motion="off"` there stops every animation and transition but those marked
  `data-motion-essential`. Tailwind's `transition-*` utilities take the scaled duration too. At
  normal speed most take 200ms or less (`--motion-base`), a panel's slide 270ms, and a highlight
  1.6s. A device set to reduce motion keeps fades and drops travel and growth (the distance and
  scale tokens go to nothing). The utilities are `motion-backdrop` and `motion-dialog` for modals
  (every modal has them through `overlayClass` and the modal classes), `motion-rise`, `motion-drop`,
  `motion-fade`, `motion-grow`, and `motion-from-end` for things that appear, `motion-pop` for
  something that changed, and `motion-flash` for a message gone to; every popover, menu, select
  list, and tooltip moves by one rule on `[data-placement]`, so a new one needs nothing. What moves:
  modals and overlays; messages that arrive while shown (`RecordStore.arrivedAt`), never history;
  the space of a message deleted while shown closing (`useDeparting`, `RecordStore.departedAt`, and
  `DepartingSpace`, which starts closing on the first frame after the render that made it, so a slow
  render does not use the animation up unseen); a message gone to flashing; reaction chips and
  mention badges popping as they grow (`useGrowthKey`); channels revealed by unfolding a category
  and communities of a folder opened here dropping in; rows gliding to new places when an order
  changes (`useReorderGlide`); the thread panel and member list sliding in, and the member drawer
  sliding out and back; call tiles, the composer's files (with an upload progress bar, from
  `uploadAttachment`'s `onProgress`), the sync banner, and the Jump to latest pill appearing;
  speaking rings fading; the typing indicator's dots lighting in turn. Code that moves things itself
  reads `useMotion` (off, reduced, scale).
- The channel list (and the DM list in its place), the member list, and the thread panel are
  `ResizablePane`s (`src/features/layout`): each has an edge, a `separator`, that the reader drags,
  moves with the arrow keys (Shift for bigger steps, Home and End for the bounds), or double-clicks
  (or presses Enter on) to reset. The width is a device preference per pane (`paneSizes.ts`:
  `layout.<pane>.width`), kept when a drag ends and read within the pane's bounds. Each is kept with
  its pane's layout version, and a width kept under another version is ignored, so an update that
  changes a pane enough to need it raises that pane's version and resets it alone; otherwise widths
  are left as the reader made them. On one-pane screens a pane fills the screen and has no edge.
- Every list sidebar, the channel list's and the DM list's, is drawn by the same two pieces:
  `SidebarHeader` (its title and plain icon buttons, `headerIconButtonClass`, spaced so their touch
  areas never overlap) and `SidebarFooter` (the call bar and the user bar). The bar at the head of
  every pane (`SidebarHeader`, `ChannelHeader`, `DmHeader`, the thread panel's) takes
  `pane-head-height` (`styles.css`) and centres what it holds, so the rules under bars side by side
  meet in one line, as the user bar's and the composer's do at the foot (`composer-foot-height`,
  added up from the `--composer-*` properties the composer is drawn with, so size the composer
  through them); a new pane's bar takes it too. A page of its own beside the community rail (the
  Administration Dashboard, activity, saved messages) is a `RailPage`, whose rail has the user bar
  at its foot and whose content scrolls only up and down.
- Events are routed by the server to the communities the user belongs to and to the user alone,
  leaving out channels they may not view, so the client filters nothing itself. An event about a
  user reaches the client once per community shared with them; every copy carries the same `eventId`
  on its frame and `EventStream` drops all but the first of the last few thousand ids it has seen.
- Update events and update requests are JSON Merge Patches: an absent field is unchanged, `null`
  clears a nullable field. Apply them field by field; never replace a cached record wholesale with
  an update payload.
- Ids are ordered with `compareIds` and instants with `compareInstants`
  (`packages/protocol/src/order.ts`), never `localeCompare`, whose order depends on the reader's
  language. Names are compared the way the server compares them, with `toLowerCase`, not a collator.
- A time the server stamped (an expiry, a ring's `until`, a poll's close) is judged on that
  deployment's clock: `AspenClient.clock` (`ServerClock`, `packages/protocol/src/serverClock.ts`),
  whose offset `AspenSync` takes from each `ready` frame's `serverTime`, zero for a server without
  it. The offset is saved on the device for each deployment (`ClockOffsetStore`), and a run starts
  from the saved one until its first `ready`; `ServerClock.heard` is true only once a `ready` of
  this run has been taken, which is what anything that cannot be undone waits for. Never compare one
  with `Date.now()`. What the device stamped itself, on receipt, it judges with its own clock.
  `docs/architecture/deployments.md` lists each judgement.
- A read that fails is not a read that found nothing. Only the answer that means it (a Problem's
  `notFound`, through `refusedWith`; a `404` from an endpoint an older deployment may lack) is taken
  as absent. Any other failure is surfaced or tried again, never installed as an empty list.
- Every `RecordStore` method that changes what a topic shows does so inside `#batch`, which is what
  tells listeners; a write outside one changes the store and re-renders nothing.

## UI

- Whatever waits on the network stands in skeleton meanwhile (`Skeleton` and `LoadingLabel`,
  `src/features/layout/Skeleton.tsx`, and the shaped ones in `ScreenSkeletons.tsx` and
  `MessageSkeleton.tsx`), sized like what it stands for, or a conservative guess where that cannot
  be known, so nothing moves when it arrives; it pulses gently, still where the reader asks for less
  motion, is hidden from assistive technology, and the region says it is busy and names what it
  waits for. A record fetched on demand is waited on only until the server says it does not exist
  (`RecordStore.missing`, `markMissing`, on the topic its record would come on; `useUserLoading`,
  `useIconLoading`, `usePollLoading`), so a skeleton never stands forever and "unknown" or
  "unavailable" never flashes before the record arrives; people are named through `PersonName` and
  `PersonAvatar` for that. A picture keeps its room while it loads: an uploader measures it
  (`measurePicture`) and the attachment records its width and height, a link preview's picture
  carries the size the server read from its header (`imageWidth`, `imageHeight`), and a picture
  without either keeps a conservative box.
- Components come from `react-aria-components`. Do not reach for `react-aria` hooks or another
  component library unless React Aria genuinely lacks the primitive; if so, say why in a comment.
- Every screen and dialog passes axe (`@axe-core/playwright`): `e2e/accessibility.spec.ts` audits
  them in every palette and both colour schemes on Chromium (the default palette at more contrast
  too), and in the default palette on the other browsers and phones. So every ink token, `ink-faint`
  included, reaches 4.5:1 on each surface text sits on; a new palette or token must too. Content
  sits in landmarks: each sidebar is a `section` named by its `h1`, the conversation is `main`, and
  where one pane shows at a time (`useOnePane`) the pane shown is `main` and its title the `h1`,
  headings below it moving up a level. A popover is audited without the landmark rule, since React
  Aria renders it at the end of the page, outside every landmark, as a floating layer must be. A
  region that may scroll sideways is focusable (`tabIndex={0}`) so a keyboard can scroll it.
- Colour comes only from the semantic tokens in `src/styles.css` (`bg-surface`, `text-ink-muted`,
  `border-line`, `bg-accent`, `text-danger`, ...). Do not use Tailwind's named colours or `dark:`
  variants: each token is a `light-dark()` pair inside a palette, and a palette is a `[data-theme]`
  block of variables that `src/theme/palettes.ts` switches at runtime. Which of each pair shows is
  the root's `color-scheme`: `light dark`, following the system, unless the user chose Light or Dark
  under Appearance (`applyThemeMode`, kept per install like the palette). Nothing may read
  `prefers-color-scheme` itself, since that ignores the user's choice. Scroll bars take the palette
  too: `scrollbar-color` on the root, the faint ink over the pane's own ground, inherited by every
  scroller and given back to the system under forced colours. Nothing sets `scrollbar-width` or
  draws a bar with `::-webkit-scrollbar`, which would replace the platform's bar, its overlay
  behaviour included. More contrast (`applyContrastMode`, kept per install, following the system's
  `prefers-contrast` unless the user chose Standard or More) is `data-contrast="more"` on the root,
  which draws every palette's muted and faint inks and lines nearer its ink; a token added to a
  palette that text or edges use needs its more-contrast value there too.
- Colour is never the only way something is told. Statuses are shapes (`PresenceMark`: a dot, a
  crescent, a ring), a link inside text is underlined, and a choice among tinted options is ticked.
  Under forced colours (Windows' contrast themes), which flatten backgrounds and drop box shadows
  and so Tailwind's rings, `styles.css` outlines focus and whatever is selected, current, or
  pressed; a mark drawn only as a fill (a track, a progress bar, a dot) takes `forced-fill`, and one
  drawn only as a ring (someone speaking, a chosen picture) takes `forced-outline`.
- Type comes only from `font-sans` and `font-mono` (`--font-sans` and `--font-mono` in
  `src/styles.css`), never a family named in a component: the user may choose their own font for
  either (`docs/architecture/fonts.md`), and the stacks hold the bundled fallbacks for every script
  and for emoji. Text is sized with Tailwind's type scale (`text-sm`) or `em`, never a fixed `rem`
  or pixel size (but for marks drawn to fit a box of their own: a badge's count, a picture's
  initials), so the system's text size (Larger Text on iOS) and, inside messages and the message box
  (`.message-text`), the reader's message text size reach it (`preferences.md`).
- Icon-only controls get a `Tooltip` (`src/features/layout/Tooltip.tsx`) whose text is also their
  `aria-label`, so the tooltip and the accessible name never disagree.
- Something done and done with, where nothing on the page will say so (text copied), is said in a
  toast: `toast(text)` (`src/features/layout/toast.ts`, React Aria's toast queue) from anywhere,
  shown by `Toasts` for a few seconds, dropping in over the top of the channel's messages
  (`ChannelScreen`, and the thread panel's own where it is the whole screen); the root mounts a
  `fallback` region fixed to the top of the page, shown only while no channel's region is mounted,
  so a toast sent from the channel list or a dialog opened there still shows, once.
- Icons come from `@phosphor-icons/react` (MIT, imported by their `…Icon` names, tree-shaken). One
  Phosphor lacks is drawn from Phosphor's own geometry, in all six weights, into `src/icons/` as a
  Phosphor icon on its `IconBase`, by a script that first checks its drawing of the original against
  Phosphor's: `HeadphonesSlashIcon` (a deafened call), by `scripts/headphones_slash.py`. Prefer an
  icon to an emoji glyph in controls. Emoji reactions use `emoji-picker-react` with native glyphs,
  loaded lazily by `src/features/messages/Reactions.tsx`; it fetches nothing.
- Styling is Tailwind CSS 4 with `tailwindcss-react-aria-components`, so interaction states are the
  `pressed:`, `selected:`, `focus-visible:`, `invalid:` variants driven by React Aria's data
  attributes. Do not add `:hover`/`:active` CSS by hand for those states.
- Phones get the same app, one pane at a time. Below Tailwind's `md` breakpoint, which `styles.css`
  redefines as 48rem wide on a screen at least 30rem tall or with a mouse or trackpad, so a phone
  held sideways keeps its one pane, a list (the channel list, the DM list) and a conversation never
  share the screen: a conversation takes the whole width, the community rail included, and its back
  link leads to the list. Layout choices made in code use `useMediaQuery(MEDIUM_SCREEN)`
  (`src/features/layout/useMediaQuery.ts`) so they agree with the class names; `CommunityIndex`, for
  one, opens the first channel only on a wide screen, since on a narrow one the index is the channel
  list. Below Tailwind's `lg` breakpoint, where there is no room for the member list beside a
  channel, it is a drawer over the channel instead (`Drawer`, `src/features/layout/Drawer.tsx`, a
  modal at the inline end, or at the bottom for a sheet): the channel header's members button opens
  it, and a finger swiping across the channel toward the inline start draws it out and back toward
  the end puts it away (`useSwipe`, `src/features/layout/useSwipe.ts`). It follows the finger and,
  as the finger lifts, goes the way it was thrown or, if it came to rest, whichever way it is more
  than half; where motion is reduced it fades in and out in place. A finger moving mostly up or
  down, or across something that scrolls sideways, is left to scroll, and a swipe's moves stop at
  the swipe, so the message list, which follows a finger itself on iOS, does not move with one. The
  Android back button puts the drawer away.
- A row of a list holds as little as it can, since a list draws hundreds: every React Aria control
  holds its own state (a `Button` close to a hundred hooks, a closed `Popover` or `ModalOverlay`
  more), drawn or not. A popover, modal, or menu that each row of a list has is wrapped in
  `OnceOpen` (`src/features/layout/OnceOpen.tsx`), which builds it from when it first opens;
  `Tooltip` does the same for every tooltip. Controls a row shows only while it is in use are built
  only then, with a way kept for the keyboard and assistive technology to reach them, as a message's
  actions are. `docs/architecture/message-list/memory.md` has the figures and how to measure a row.
- A right click opens the app's menu of what is under it (`useContextMenu` and `ContextMenu`,
  `src/features/layout`; see `docs/architecture/context-menus.md`), the actions it offers being the
  components the place's buttons use (`IconAction` inside `ActionsAsMenuItems`, `MenuAction`) so the
  two never drift apart. Every new thing a reader might act on that has actions of its own takes a
  context menu with them. The browser's own menu is kept with Shift, in text fields, on playing
  media, and over selected text (`wantsNativeMenu`); a right click that opens something else claims
  the event with `claimContextMenu`. A finger's long press is never a context menu.
- Copy to the clipboard with `copyText` (`src/features/layout/clipboard.ts`), never
  `navigator.clipboard` directly: the Clipboard API is missing on a page served over plain HTTP,
  such as a dev server a phone reaches by address, and `copyText` falls back to a copy that works
  there and in iOS Safari.
- Save a file with `saveFile` (`src/features/layout/saveFile.ts`), never a download link of your
  own: the mobile apps' web views cannot follow one, and `saveFile` hands the file to the system's
  picker there.
- Nothing may depend on hover, which a touch screen does not have. A control revealed on hover is
  also revealed by focus, or offered another way on a touch screen: a message's actions
  (`MessageActions`, icons at `ACTION_ICON`) show on hover or focus where there is a pointer, in a
  bar positioned out of the layout and rising over the message before (as far as the top of the list
  or the row's container leaves room), so the header stays one line of text tall and the body sits
  right under it; the bar is built only for the rows in use, the one under the pointer and the one
  holding focus (`useRowEngagement`), and every other row keeps one unseen button in its place that
  hands focus on to the actions (`ActionsStandIn`); and on a touch-only device (`TOUCH_ONLY`) a long
  press on the message (`useLongPress` from `react-aria`, the one hook taken from it, since the
  components package has no long press) opens them in a sheet sliding up from the bottom over a
  darkened screen (`MessageActionSheet`, a `Drawer` at the `bottom` edge, which a finger pulls down
  to put away), with a tap felt in the hand in the apps (`haptics.ts`, `@capacitor/haptics`): the
  actions are a list of icons with their names beside them (`MessageActions` given `open`, each
  through `IconAction`), and above it the quick reactions, the reader's five most used emoji
  (`useFrequentEmoji`, topped up by `quickReactions`' defaults) and an unnamed Add a reaction
  button, which is not in the list again, then when the message was sent. The press owns the message
  there, so the browser's text selection is off on it and Copy text is among the actions. Every
  action closes the sheet: the ones that open something (the reaction picker, who reacted, delete)
  open it in the sheet's place, as `MessageItem`'s own, since a sheet or dialog inside the sheet
  would go with it (`MessageSheet`, `ReactionPickerOverlay`, `ReactionsDialog`,
  `DeleteMessageModal`). Every emoji picker (a reaction's, a poll option's, a status's) opens
  through `EmojiPickerOverlay` (`src/features/emoji`): on a touch-only device a sheet from the
  bottom like the actions', the picker filling its width in whole rows of emoji, its search left
  unfocused so the keyboard does not rise over them; elsewhere a popover by its button. Otherwise a
  control is shown outright with `pointer-coarse:`. Small icon controls take `tap-target`
  (`src/styles.css`), which widens what a finger can hit to 44px on a touch screen without moving
  anything; controls side by side are drawn larger with `pointer-coarse:` instead, so their areas do
  not overlap. The app pads itself by the safe-area insets, since the page is laid out under a notch
  (`viewport-fit=cover`); a modal's overlay sits outside `#root` and pads itself the same way
  (`overlay-inset`).
- Every modal is drawn in `modalClass` (or `wideModalClass`) from `src/features/invites/dialog.ts`,
  which never grows taller than the screen and scrolls within itself, so a long form on a phone
  reaches its buttons. Build new modals on those rather than on a class string of their own. A modal
  or card of several sections draws each as a plane raised off a plainer ground: `planesModalClass`,
  `widePlanesModalClass`, or `columnPlanesModalClass` for the modal, `planeClass` for a section
  (`planeSurfaceClass` for one that lays out its own contents, such as a list), and `PlaneColumns`
  to let planes stand in two or three columns where the modal is wide enough
  (`columnPlanesModalClass` is wide enough for three). Settings, Sign-in and security, community
  settings, the bots dialog, the user card, and the Administration Dashboard's sections are drawn
  this way. Every modal is titled with `DialogHeading` (`src/features/layout/DialogHeading.tsx`),
  which puts a Phosphor X in its top right that closes it through the `Dialog`'s `close` slot, and
  on a later step of a stepped dialog (`OptionButton`s first, as Add new) an arrow before the title
  back to the choice (`onBack`). It lays out every control its row holds, so it is never wrapped in
  a row of someone else's, where the title would stop taking the width that puts the X in the
  corner; a control a title needs beside it is a prop of `DialogHeading`. A modal has no other
  button that only closes it (no Cancel, Close, Done, or OK); whatever closing must do (answering
  the screen picker, abandoning a crop) goes in the overlay's `onOpenChange`, which the X, Escape,
  and a click outside all reach. A modal with a Save button is wrapped in `UnsavedChangesGuard`
  (`src/features/layout/UnsavedChangesGuard.tsx`), which asks before closing on changes not yet
  saved: a modal that is one form passes it `dirty`, each form of a modal of several reports through
  `useUnsavedChanges`, and a close right after a save goes through the guard
  (`docs/architecture/unsaved-changes.md`). The exceptions are a modal that must not be left before
  the reader acts, such as the recovery codes, and an incoming call
  (`DialogHeading closeButton={false}`), whose Accept and Decline are the ways out; a click beside
  it does nothing, and Escape declines. A sheet of choices at the bottom of the screen (`Drawer` at
  the `bottom` edge, as a message's actions on a touch screen) is a menu more than a dialog: it is
  named for assistive technology alone, shows a handle rather than a title, and is put away by a tap
  above it, a pull down, Escape, or the Android back button.
- User-facing strings live in `packages/app/src/i18n/locales/en.json`, nested by feature, with
  camelCase keys matching the server's locale files; `messages.ts` gives it to the app as `en` and
  its shape as `Messages`. It is plain JSON so translation platforms read and write it as they find
  it: each language is a file of the same shape beside it, laid over English (`translated` in
  `locales.ts`) so a string not yet translated reads in English. Each string is an ICU MessageFormat
  template, which `format` (and `formatNodes`, for elements) fills: a count of something is given as
  a number, not as text, so a translation may choose a plural form by it even where English needs
  none, and words that change with it are a plural in the template
  (`{count, plural, one {# reply} other {# replies}}`), never a second key for one, which English
  alone would get right. A template's plural forms, and how `#` and `{n, number}` write their
  number, are those of the catalogue it comes from (`register`). Server Problem text is already
  localized and is shown as-is. The language shown (`src/i18n/locales.ts`, `I18nProvider`) is the
  account preference `LANGUAGE`, which Settings sets and `FollowLanguagePreference` applies once the
  account's preferences are read, or `automatic`, which follows the browser's languages; this
  install remembers the last one for the sign-in screen. It picks the catalogue (English, a
  translation named in `LANGUAGES`, or the pseudo-locales `en-XA` and `ar-XB` made from English by
  `src/i18n/pseudo.ts`), React Aria's locale, the document's `lang` and `dir`, and the languages
  every `AspenClient` request and event stream asks servers to write in (`setPreferredLanguages`).
  Dates and numbers are formatted in that locale through `useDateFormat` and `useNumberFormat`
  (`src/i18n/format.ts`) and the dashboard's `useFigures`, never `Intl` with the browser's default.
  The language list (`LanguageSection`) names each catalogue in itself, from `NATIVE_NAMES` or
  `Intl.DisplayNames`, marks the ones `BETA` holds, and while one of those is shown links to the
  project's issue tracker (`issues` in `virtual:build-info`) for mistakes. The few strings the
  native shells show on their own (a push's placeholder text, iOS's permission prompts) are
  translated beside the catalogue: Android's `values-<language>/strings.xml`, and iOS's
  `<language>.lproj/Localizable.strings` in the app and the notification extension and
  `InfoPlist.strings` in the app, each a variant group in the Xcode project with the language in
  `knownRegions`. Layout is written for both directions: logical utilities (`ms-`, `pe-`, `start-`,
  `border-s`, `text-start`), never `ml-`, `pr-`, `left-`, `border-l`, or `text-left`, and an icon
  that points somewhere (a back arrow, a next caret) mirrors with `rtl:-scale-x-100`; a chart of
  time keeps `dir="ltr"`.
- Three builds of the same code: `pnpm build` (web, served from a site root, real URL paths),
  `pnpm build:shell` (`--base ./`, used by the mobile package, which loads the bundle from an
  app-local origin and routes after a `#`), and `pnpm build:desktop` (the same for the desktop
  package's `file://` page). Both write their Content Security Policy into the page (`shellPolicy`
  in `vite.config.ts`), since neither page comes with headers; the web build's comes from the
  server. Never write an absolute `/assets/…` URL by hand; let Vite resolve assets so every build
  works.
- Routing is TanStack Router (`src/router.tsx`), code-based, one route tree for every shell.
  Anything a user might want to share is a route: `/communities/{id}/channels/{id}`,
  `.../messages/{id}`, and `.../threads/{id}`, and the same under `/dms/{id}` for DMs. Read params
  with `useParams`; navigate with `Link` and `Navigate` rather than by building URLs. The message
  components live under both trees, so they take the channel's home (a community id, or `null` for a
  DM) and build their links with `src/features/messages/links.ts`. A message link's id segment
  leaves the URL once the reader scrolls on their own (wheel, touch, scrollbar, or a navigation key,
  tracked by `ListScroller`); scroll events the browser fires for layout changes, image loads, or
  scripted scrolling do not count, and dropping the segment never reloads the window. History pages
  in on its own, well ahead of the reader (`useHistoryPaging`, through `AspenSync`'s `loadOlder` /
  `loadNewer`, `HISTORY_PAGE_SIZE` messages at a time): within `LOAD_AHEAD_SCREENS` of the end they
  are heading for, as their own wheel, finger, or keys last moved the list, and never at the end
  behind them (within `LOAD_UNSURE_SCREENS` of either while that is unknown): a page read at one end
  of a full window drops messages from the other, and reading at both would trade pages back and
  forth, changing what is above the view each time. Nor is a page read whose arrival would drop
  messages within `LOAD_UNSURE_SCREENS` of the view (`roomFor`): in a channel a little longer than
  the window, and only a few screens tall, reading ahead would otherwise drop the very messages
  being read. The store keeps the window at most `WINDOW_MAX_MESSAGES` long, evicting the far end's
  records, except that a window followed live grows to `LIVE_WINDOW_MAX_MESSAGES` (twice that)
  before its oldest go, since the reader may be on the oldest of a full window when a message
  arrives. The Jump to latest pill is offered while the window lacks the newest messages, and while
  the view is at least a screen above the newest it holds (`farBack`), so a reader a few screens up
  in a channel followed live has it too; within a screen of the bottom it goes. A window that is not
  at the latest, whether loaded around a link or trimmed at its newer end, shows the jump control,
  which reloads the newest page.
- The UI thread is the only thread. Anything that awaits (network, storage) must not block
  rendering; keep async work in effects or event handlers and surface pending state in the UI.
- What the writer picked (a tag, a command's argument, a custom emoji) is remembered by its range in
  the draft (`usePickedText`, `src/features/messages/picks.ts`) and encoded from that range. Never
  find a pick again by searching the text for its name, which other text and other picks can share.
  A new kind of pick is a `Picked` kind, not a map keyed by what is shown.
- A link pasted, scanned, or opened is read as an address and its whole path matched against a route
  (`routeAddress`, `src/features/qr/routeAddress.ts`), and its host says whose it is; never search
  text for a piece of a route. A bot command's pattern is compiled through `compilePattern`
  (`src/features/commands/pattern.ts`), which gives `\d`, `\w`, `\s`, `\b`, and `.` the server's
  meaning; it, the server's check, and `spec/bot_command_pattern_vectors.json` change together.
- A spoiler is found by `remarkSpoilers` alone, reading each text as `markersOf` gives it
  (`markerText.ts`: a marker character written with a backslash or as a character reference is none,
  but for a table cell's `\|`). Every line of a message shown outside it (a notification's wording,
  a reply's line, a search result, a scheduled or held message's row) masks through `maskSpoilers`
  (`src/features/messages/maskSpoilers.ts`), never a pattern of its own, and whoever only needs to
  know whether a body can hold one asks `mayHoldSpoiler`; these, the server's
  `notification::spoilers`, and `spec/spoiler_vectors.json` change together. A plugin that makes,
  splits, or joins text nodes before `remarkSpoilers` records where they were written (`extentOf`)
  and carries their markers (`sliceText`, `appendText`).
- A system notification says what the deployment says of the message (`AspenSync.notificationText`),
  read only once it is certain to be shown, within `SERVER_TEXT_WAIT_MS` and `ReadBudget`; past
  either, or from a deployment that says nothing, it says the app's own wording (`describe`), which
  names emoji and masks spoilers too.
- A switch or table over a generated union names every member (`Record<Union, …>`, or a `default`
  that is `satisfies never`) and says what a value this build's types lack shows as, since a newer
  deployment may send one (`kindActions`, `channelGlyphKind`).

## Verification before handing work back

```sh
npm run format && pnpm typecheck && pnpm lint && pnpm test
```

`npm run format` (Prettier, configured by the repository root's `.prettierrc` and by
`.prettierignore`) runs after every change to a client file or to any Markdown file; it rewrites
TypeScript, JavaScript, JSON, Markdown, CSS, YAML, and HTML under `client/`, and every Markdown file
git tracks in the repository, wrapping prose at 100 columns.

Run `pnpm e2e` when a change touches the login flow, the layout, or anything the Playwright specs
cover. The suite runs against a stubbed server in Chromium, Firefox, and WebKit at desktop size and
on two phones (`phone-chromium`, a Pixel 7, and `phone-webkit`, an iPhone 14), which also run
`e2e/mobile.spec.ts`: the one-pane navigation, no sideways scrolling, tap-revealed message actions,
44px touch areas, and pickers that fit the screen. Specs that need a signed-in account with
communities, channels, a thread, and a DM sign in to the stubbed world in `e2e/world.ts` (its
records, sub-worlds, and routes are under `e2e/world/`), which refuses any request it does not
answer with a Problem naming it. Outside CI a run uses at most four workers, each with its own
browser; the Docker suite starts its own dev server too, so run it separately from a local run
rather than alongside one. `E2E_PORT` picks the dev server's port (5173 by default) when another one
is already running there. `pnpm e2e:docker` runs the suite, or the projects named after it
(`pnpm e2e:docker --project=phone-webkit`), in Playwright's own Docker image, which has every
browser: WebKit has no supported build for most Linux distributions (Arch among them), and this is
how to run the WebKit projects there. Add browser-specific regressions there rather than in unit
tests; CI runs the Chromium desktop and phone projects.
