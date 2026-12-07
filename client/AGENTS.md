# Aspen client — agent instructions

This directory is a pnpm workspace containing the cross-platform Aspen client. The root `AGENTS.md`
applies here in full: its standards (Hold a rule by construction, the access and stays-in-step
checklists, Assumptions nothing enforces), the comment rules, seeking clarification, and not
committing to `main`. The rules below are specific to the client; where one is a root rule applied
here, it names the root's and gives the client's means.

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
- [`accounts.md`](docs/architecture/accounts.md): several accounts on one install, each on any
  deployment: the setting, the account in front and those connected behind it, adding and signing
  out, and what is kept per account or once per device.
- [`administration.md`](docs/architecture/administration.md): the dashboard's tabs, the permissions
  each needs, directories, moderation log, growth charts, registration invites, identity providers,
  and foreign users' bans.
- [`age-gate.md`](docs/architecture/age-gate.md): asking the phone whether its user is under 18, and
  the message that is all the app shows when it is.
- [`android-builds.md`](docs/architecture/android-builds.md): the Android app's build in CI, the APK
  it keeps, installing it, and its version.
- [`apple-builds.md`](docs/architecture/apple-builds.md): the iOS and macOS builds in CI, signing
  the dmg and notarizing it (stapled later by `notarized-dmg.yml`), the App Store build for
  TestFlight, and the secrets they need.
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
- [`icons.md`](docs/architecture/icons.md): the app's icons drawn from one mark by
  `scripts/export_icons.py`, and the icons inside the app.
- [`ios-app.md`](docs/architecture/ios-app.md): the iOS project and its UI tests.
- [`layout.md`](docs/architecture/layout.md): resizable panes, sidebars and bars, one pane at a time
  on phones, the member drawer, touch and long presses, toasts, and skeletons.
- [`localization.md`](docs/architecture/localization.md): the string catalogue and its ICU
  templates, the language shown, the native shells' strings, and both directions.
- [`message-list.md`](docs/architecture/message-list/index.md): how the message list scrolls itself
  on iOS, keeps what is in view still, renders pages, moves between messages by keyboard, reads out
  arrivals, what a row and the store hold in memory, and the tests that hold it to that.
- [`message-rendering.md`](docs/architecture/message-rendering/index.md): Markdown, code
  highlighting, spoilers, linkifying, attachments, inline images, and video cards.
- [`modals.md`](docs/architecture/modals.md): the overlay, frame, and title row every modal shares,
  the title row staying at the top while a modal scrolls, and the modals that fill a touch-only
  screen.
- [`motion.md`](docs/architecture/motion.md): animation durations and the reader's speed, the motion
  utilities, and what moves.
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
- [`saved-and-activity.md`](docs/architecture/saved-and-activity.md): saved messages, the activity
  feed, its tabs and filters, marking read from it, and the rows and pages they share.
- [`screen-sharing-and-game-capture.md`](docs/architecture/screen-sharing-and-game-capture/index.md):
  the desktop shell's libobs helper, Linux's application audio, the game capture dialog, and the
  screen picker.
- [`search.md`](docs/architecture/search.md): message search across channels, communities, and
  deployments.
- [`sending-while-uploading.md`](docs/architecture/sending-while-uploading.md): the session's
  uploads, sending a message before its files arrive, the unsent messages at the foot of the list,
  taking one back, what the page's going loses, and a phone's native uploads in the background.
- [`server-connection.md`](docs/architecture/server-connection.md): `AspenClient`, the event stream,
  retries, sideloads and lists, `RecordStore`, reads that land after events, and the server's clock.
- [`settings-search.md`](docs/architecture/settings-search.md): finding a setting in Settings,
  community settings, and the dashboard, its indexes and anchors, and going to it and outlining it.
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
- [`unsaved-changes.md`](docs/architecture/unsaved-changes.md): asking before a modal with a Save
  button closes on changes not yet saved.
- [`voice.md`](docs/architecture/voice/index.md): `VoiceCall`: joining, media, screens and cameras,
  call state, per-person volume, the call screen, DM calls and rings, and moderation.

[`docs/development/testing.md`](docs/development/testing.md) is the browser suite: its projects, the
stubbed world, and running WebKit through Docker.

## Talking to the server

[Talking to the server](docs/architecture/server-connection.md) holds each of these in full, with
the mechanisms behind them.

- Every request goes through `AspenClient` (`packages/protocol/src/http.ts`), which attaches the
  bearer token, refreshes the session token before it expires and on a `401`, and replays the
  request once. Do not call `fetch` directly for API traffic.
- A session the server refuses with `twoFactorEnrollmentRequired` or `emailVerificationRequired` is
  flagged by `AspenClient`, and the root layout shows the enrollment or verification screen instead
  of the app. Security changes the server says need a fresh verification go through `useReauth()`
  (`src/features/security/reauthContext.ts`), which resolves to `undefined` when the user declines,
  so an action that has no result of its own returns one to tell success apart.
- Every endpoint may answer `429` `rateLimited`; `AspenClient` retries a read once when the wait is
  short (`RATE_LIMIT_RETRY_MAX_MS`). Code that polls stays well inside the server's built-in limits
  (`server/app/src/rate_limits.toml`), as presence polling does.
- Errors are RFC 9457 Problems. Branch on `problem.code`, never on `title` or `detail`, which are
  localized prose for display. `unwrap()` converts a failed openapi-fetch result into an
  `ApiProblemError` for callers that prefer exceptions.
- The event stream (`packages/protocol/src/events.ts`) resumes from the last sequence it delivered.
  When it reports `onResyncRequired`, throw away cached state and re-bootstrap from REST before
  applying further events; what `ready` says the replay could not vouch for (`replayComplete`,
  `replayedSince`) makes `AspenSync` read its state again. Supply `authenticate` from
  `AspenClient.freshSessionToken` so a rejected token is refreshed rather than retried.
- The server routes events to whoever may see them, so the client filters nothing itself; an event
  that may arrive more than once carries an `eventId`, and `EventStream` drops repeats.
- Whatever tries the server again after a failure waits a random time in a window that grows with
  each failure (`reconnectDelayMs`), and at least what the server asked, spread over as long again
  (`serverDelayMs`). Never retry at a fixed interval or at once: when a server restarts, or an ISP's
  customers come back from an outage, every client would return at the same moment.
- Prefer one read with `include` over a fan-out of per-community or per-message requests. A list
  read by cursor ends at `nextCursor === null`, never at a short page (`useCursorPages`,
  `useCursorLog`, `RecordStore.listCursor`); a channel's window ends where `moreBefore` and
  `moreAfter` say.
- Server state lives in `RecordStore` (`packages/protocol/src/store.ts`), kept current by
  `AspenSync` (`sync.ts`). Components read it through the hooks in `src/api/hooks.ts`; never copy
  server records into component state or fetch them with `client.api` from a component. New reads
  and writes go in `AspenSync`, and new record types go in the store with their event handling.
- The store is bounded, so a message's record may be gone whenever nothing subscribes to it:
  whatever shows a message by id reads it on demand (`useMessageOnDemand`), and a new map keyed by
  message, channel, or user says what removes its entries.
- Every `RecordStore` method that changes what a topic shows does so inside `#batch`, which is what
  tells listeners; a write outside one changes the store and re-renders nothing.
- A REST response never overwrites a record the stream touched while the request was in flight (What
  a client already holds stays in step, 5, in the root `AGENTS.md`). A write's response only fills
  in a record the stream has not delivered yet. A new read installer takes the time its request was
  sent (`since`) like the rest; a new record type gets a touch time, and a tombstone if events can
  remove it.
- Counts kept up by events are idempotent under replay (the same checklist, 4): the event carries
  the total, or the client can tell a repeat. When the server can send the total, ask for it rather
  than counting.
- Update events and update requests are JSON Merge Patches. Apply them field by field; never replace
  a cached record wholesale with an update payload.
- Ids are ordered with `compareIds` and instants with `compareInstants`
  (`packages/protocol/src/order.ts`), never `localeCompare`; names are compared with `toLowerCase`,
  as the server compares them, not a collator (Assumptions nothing enforces, 6).
- A time the server stamped is judged on that deployment's clock, `AspenClient.clock`
  (`ServerClock`), never against `Date.now()`; anything that cannot be undone waits for
  `ServerClock.heard`. What the device stamped itself, on receipt, it judges with its own clock
  (Assumptions nothing enforces, 7).
- A read that fails is not a read that found nothing (Assumptions nothing enforces, 8). Only the
  answer that means it (a Problem's `notFound`, through `refusedWith`; a `404` from an endpoint an
  older deployment may lack) is taken as absent. Any other failure is surfaced or tried again, never
  installed as an empty list.

## UI

### Components and styling

- Components come from `react-aria-components`. Do not reach for `react-aria` hooks or another
  component library unless React Aria genuinely lacks the primitive; if so, say why in a comment.
- Styling is Tailwind CSS 4 with `tailwindcss-react-aria-components`, so interaction states are the
  `pressed:`, `selected:`, `focus-visible:`, `invalid:` variants driven by React Aria's data
  attributes. Do not add `:hover`/`:active` CSS by hand for those states.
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
- Icons come from `@phosphor-icons/react`; one Phosphor lacks is drawn from Phosphor's own geometry
  by a script, as [Icons](docs/architecture/icons.md) says. Prefer an icon to an emoji glyph in
  controls. The apps' own icons are drawn by `scripts/export_icons.py` from one definition of the
  mark: change the mark there and run it again; never edit its outputs by hand.
- Every animation and transition takes its duration from the motion tokens in `styles.css`, which
  follow the reader's motion speed and their device's reduced motion, through the `motion-*`
  utilities; code that moves things itself reads `useMotion`. [Motion](docs/architecture/motion.md)
  lists the utilities and what moves.

### Accessibility

- Every screen and dialog passes axe (`@axe-core/playwright`): `e2e/accessibility.spec.ts` audits
  them in every palette and both colour schemes on Chromium (the default palette at more contrast
  too), and in the default palette on the other browsers and phones. So every ink token, `ink-faint`
  included, reaches 4.5:1 on each surface text sits on; a new palette or token must too.
- Content sits in landmarks: each sidebar is a `section` named by its `h1`, the conversation is
  `main`, and where one pane shows at a time (`useOnePane`) the pane shown is `main` and its title
  the `h1`, headings below it moving up a level. A popover is audited without the landmark rule,
  since React Aria renders it at the end of the page, outside every landmark, as a floating layer
  must be. A region that may scroll sideways is focusable (`tabIndex={0}`) so a keyboard can scroll
  it.
- Icon-only controls get a `Tooltip` (`src/features/layout/Tooltip.tsx`) whose text is also their
  `aria-label`, so the tooltip and the accessible name never disagree.
- A form that marks a field invalid clears that error as soon as the field is edited, since an
  invalid React Aria field blocks the form's next submission.

### Layout, phones, and touch

[Layout and touch](docs/architecture/layout.md) has the mechanisms behind each of these.

- Phones get the same app, one pane at a time, below Tailwind's `md` breakpoint (which `styles.css`
  redefines). Layout choices made in code use `useMediaQuery(MEDIUM_SCREEN)`
  (`src/features/layout/useMediaQuery.ts`) so they agree with the class names.
- The bar at the head of every pane takes `pane-head-height`, so the rules under bars side by side
  meet in one line; a new pane's bar takes it too, and the composer is sized through its
  `--composer-*` properties. A page of its own beside the community rail is a `RailPage`. Every list
  sidebar is drawn by `SidebarHeader` and `SidebarFooter`.
- Nothing may depend on hover, which a touch screen does not have. A control revealed on hover is
  also revealed by focus, or offered another way on a touch screen (a message's actions open from a
  long press, in a sheet), or shown outright with `pointer-coarse:`. Small icon controls take
  `tap-target`; controls side by side are drawn larger with `pointer-coarse:` instead, so their
  touch areas do not overlap. The app pads itself by the safe-area insets.
- A row of a list holds as little as it can, since a list draws hundreds: every React Aria control
  holds its own state (a `Button` close to a hundred hooks, a closed `Popover` or `ModalOverlay`
  more), drawn or not. A popover, modal, or menu that each row of a list has is wrapped in
  `OnceOpen` (`src/features/layout/OnceOpen.tsx`), which builds it from when it first opens;
  `Tooltip` does the same for every tooltip. Controls a row shows only while it is in use are built
  only then, with a way kept for the keyboard and assistive technology to reach them, as a message's
  actions are. `docs/architecture/message-list/memory.md` has the figures and how to measure a row.
- Whatever waits on the network stands in skeleton meanwhile (`Skeleton`, `LoadingLabel`, and the
  shaped ones), sized like what it stands for so nothing moves when it arrives, and a record fetched
  on demand is waited on only until the server says it does not exist (`RecordStore.missing`), so a
  skeleton never stands forever and "unknown" never flashes first; people are named through
  `PersonName` and `PersonAvatar` for that. A picture keeps its room while it loads.
- Something done and done with, where nothing on the page will say so (text copied), is said in a
  toast: `toast(text)` (`src/features/layout/toast.ts`) from anywhere.

### Menus and modals

- A right click opens the app's menu of what is under it (`useContextMenu` and `ContextMenu`,
  `src/features/layout`; see `docs/architecture/context-menus.md`), the actions it offers being the
  components the place's buttons use (`IconAction` inside `ActionsAsMenuItems`, `MenuAction`) so the
  two never drift apart. Every new thing a reader might act on that has actions of its own takes a
  context menu with them. The browser's own menu is kept with Shift, in text fields, on playing
  media, and over selected text (`wantsNativeMenu`); a right click that opens something else claims
  the event with `claimContextMenu`. A finger's long press is never a context menu.
- Every modal is drawn in `modalClass` (or `wideModalClass`) from `src/features/invites/dialog.ts`,
  which never grows taller than the screen and scrolls within itself; build new modals on those (and
  on the plane classes for a modal of several sections) rather than on a class string of their own.
  Every modal is titled with `DialogHeading`, whose X closes it; a modal has no other button that
  only closes it (no Cancel, Close, Done, or OK), and whatever closing must do goes in the overlay's
  `onOpenChange`. A modal with a Save button is wrapped in `UnsavedChangesGuard`.
  [Modals](docs/architecture/modals.md) has the planes, the exceptions, and sheets of choices.

### Browser APIs

- Copy to the clipboard with `copyText` (`src/features/layout/clipboard.ts`), never
  `navigator.clipboard` directly: the Clipboard API is missing on a page served over plain HTTP,
  such as a dev server a phone reaches by address, and `copyText` falls back to a copy that works
  there and in iOS Safari.
- Save a file with `saveFile` (`src/features/layout/saveFile.ts`), never a download link of your
  own: the mobile apps' web views cannot follow one, and `saveFile` hands the file to the system's
  picker there.
- The UI thread is the only thread. Anything that awaits (network, storage) must not block
  rendering; keep async work in effects or event handlers and surface pending state in the UI.

### Strings and languages

[Localization](docs/architecture/localization.md) has the catalogue, how the language is chosen, and
the native shells' strings.

- User-facing strings live in `packages/app/src/i18n/locales/en.json`, nested by feature, with
  camelCase keys matching the server's locale files. Each is an ICU MessageFormat template: a count
  is given as a number, and words that change with it are a plural in the template
  (`{count, plural, one {# reply} other {# replies}}`), never a second key for one. Server Problem
  text is already localized and is shown as-is.
- Dates and numbers are formatted through `useDateFormat` and `useNumberFormat`
  (`src/i18n/format.ts`) and the dashboard's `useFigures`, never `Intl` with the browser's default.
- Layout is written for both directions: logical utilities (`ms-`, `pe-`, `start-`, `border-s`,
  `text-start`), never `ml-`, `pr-`, `left-`, `border-l`, or `text-left`, and an icon that points
  somewhere (a back arrow, a next caret) mirrors with `rtl:-scale-x-100`; a chart of time keeps
  `dir="ltr"`.

### Builds and routes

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
  DM) and build their links with `src/features/messages/links.ts`. How history pages in, and when
  Jump to latest shows, are in [History pages](docs/architecture/message-list/history-pages.md) and
  [The composer](docs/architecture/composer-and-drafts.md).

### Text the writer and others wrote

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

`npm run format` runs after every change to a client file or to any Markdown file (see the root
`AGENTS.md`, under Standards and Expectations). Run `pnpm e2e` when a change touches the login flow,
the layout, or anything the Playwright specs cover;
[Testing the client](docs/development/testing.md) says what the suite runs, the stubbed world specs
sign in to, and how to run the WebKit projects where WebKit has no build.
