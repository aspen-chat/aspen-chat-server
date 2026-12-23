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

`packages/protocol/src/generated/` is generated from four schemas the Rust code writes at the
repository root ([Building and running](../docs/development/building-and-running.md#4-the-schemas)
names them and their generators). Do not edit generated files, do not declare server types by hand,
and do not build a request URL as a string. Use the typed openapi-fetch client
(`client.api.GET("/api/v1/channels/{channel}", …)`) so a server-side change surfaces as a compile
error here.

Which command to run:

- **`pnpm codegen:regen`** whenever the Rust code may have changed what it describes (an API, event,
  signalling, or call engine type changed here, or a pull or a branch switch brought such a change):
  it writes all four schemas afresh, from CI's `schemas` artifact when the Rust code is as it was at
  a commit CI built and otherwise by running the generators through cargo, then generates from them.
  Then fix whatever stops compiling.
- **`pnpm codegen`** generates from the schemas already at the root, getting only those missing.

Whatever writes the schemas records beside them which servers' code they describe
(`schemas_fingerprint.json`: the newest commit that changed the servers and a hash of their
uncommitted changes, `packages/protocol/scripts/serverFingerprint.ts`). `pnpm dev`, `test`, `build`,
and `typecheck` compare it with the checkout's first and stop on a difference, saying to run
`pnpm codegen:regen`; nothing regenerates on its own. `pnpm install` only warns, so an install never
fails on it. Schemas written some other way (the generators run by hand) have no record, and stop
them too. CI compares nothing: each of its jobs generates from the schemas its own run wrote.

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
- [`age-gate.md`](docs/architecture/age-gate.md): closing the app to anyone under 18, by the
  device's age signal or by asking "Are you 18 or older?", what each answer keeps, and the notice on
  the sign-in screens.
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
- [`gpui-client.md`](docs/architecture/gpui-client.md): the GPUI client in `gpui/`: its crates, what
  it shares with the TypeScript client (the server's types, the catalogue, the palettes, the fonts,
  and the vectors in `spec/`), its forks, and how it runs on Android.
- [`icons.md`](docs/architecture/icons.md): the app's icons drawn from one mark by
  `scripts/export_icons.py`, and the icons inside the app.
- [`ios-app.md`](docs/architecture/ios-app.md): the iOS project and its UI tests.
- [`layout.md`](docs/architecture/layout.md): resizable panes, sidebars and bars, one pane at a time
  on phones, the member drawer, touch and long presses, toasts, and skeletons.
- [`localization.md`](docs/architecture/localization.md): the string catalogue and its ICU
  templates, the language shown, the native shells' strings, and both directions.
- [`message-list/`](docs/architecture/message-list/index.md): how the message list scrolls itself on
  iOS, keeps what is in view still, renders pages, moves between messages by keyboard, reads out
  arrivals, what a row and the store hold in memory, and the tests that hold it to that.
- [`message-rendering/`](docs/architecture/message-rendering/index.md): Markdown, code highlighting,
  spoilers, linkifying, attachments, inline images, and video cards.
- [`modals.md`](docs/architecture/modals.md): the overlay, frame, and title row every modal shares,
  the title row staying at the top while a modal scrolls, and the modals that fill a touch-only
  screen.
- [`motion.md`](docs/architecture/motion.md): animation durations and the reader's speed, the motion
  utilities, and what moves.
- [`new-release.md`](docs/architecture/new-release.md): telling a web client page it is of a release
  since replaced, the strip that offers to reload, and reloading when a part fails to load.
- [`notifications.md`](docs/architecture/notifications.md): notification levels, the chime, system
  notifications, and every sound the app plays.
- [`plugins/`](docs/architecture/plugins/index.md): the plugin catalogue, annotations on messages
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
- [`screen-sharing-and-game-capture/`](docs/architecture/screen-sharing-and-game-capture/index.md):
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
- [`voice/`](docs/architecture/voice/index.md): `VoiceCall`: joining, media, screens and cameras,
  call state, per-person volume, the call screen, DM calls and rings, and moderation.

[`docs/development/testing.md`](docs/development/testing.md) is the browser suite: its projects, the
stubbed world, and running WebKit through Docker.

## Talking to the server

Each rule below is said in brief; [Talking to the server](docs/architecture/server-connection.md)
holds it in full, with the mechanisms behind it, under the heading linked.

- Every request goes through `AspenClient`, never `fetch`
  ([Requests](docs/architecture/server-connection.md#requests-aspenclient)).
- A session owing a second factor or a verified address shows its screen instead of the app, and a
  security change goes through `useReauth()`, whose `undefined` means declined
  ([Second factors](docs/architecture/server-connection.md#second-factors-verified-addresses-and-reverification)).
- Code that polls stays well inside the server's built-in rate limits
  ([Rate limits](docs/architecture/server-connection.md#rate-limits)).
- Branch on `problem.code`, never on `title` or `detail`
  ([Problems](docs/architecture/server-connection.md#problems)).
- On `onResyncRequired`, or what `ready` says the replay could not vouch for, cached state is read
  again from REST; the client filters no event itself
  ([The event stream](docs/architecture/server-connection.md#the-event-stream)).
- Whatever tries the server again waits a random, growing time, never a fixed one
  ([Trying again](docs/architecture/server-connection.md#trying-again)).
- One read with `include` rather than a fan-out; a list ends at `nextCursor === null`, a channel's
  window where `moreBefore` and `moreAfter` say, never at a short page
  ([Sideloads and lists](docs/architecture/server-connection.md#sideloads-and-lists)).
- Server state lives in `RecordStore`, read through `src/api/hooks.ts` and written by `AspenSync`; a
  message's record may be gone whenever nothing subscribes to it, and a store change outside
  `#batch` re-renders nothing ([The store](docs/architecture/server-connection.md#the-store)).
- A REST response never overwrites what the stream touched while it was in flight: a new read passes
  `since`, a new record type gets a touch time and a tombstone (What a client already holds stays in
  step, 5, in the root `AGENTS.md`;
  [Reads that land after events](docs/architecture/server-connection.md#reads-that-land-after-events)).
- A count kept up by events carries the total or tells a repeat (the same checklist, 4;
  [Counts](docs/architecture/server-connection.md#counts)).
- Update events and requests are merge patches, applied field by field
  ([Updates](docs/architecture/server-connection.md#updates)).
- Ids, instants, and names compare as the server compares them, never by a collator, and a time the
  server stamped is judged on `AspenClient.clock` (Assumptions nothing enforces, 6 and 7;
  [Order and time](docs/architecture/server-connection.md#order-and-time)).
- A read that fails is not a read that found nothing (Assumptions nothing enforces, 8;
  [Failed reads](docs/architecture/server-connection.md#failed-reads)).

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

[Localization](docs/architecture/localization.md) holds each of these in full.

- Every string a person reads is in `packages/app/src/i18n/locales/en.json`, an ICU MessageFormat
  template whose counts are plurals in the template, never a second key
  ([The catalogue](docs/architecture/localization.md#the-catalogue)).
- Dates and numbers go through `useDateFormat`, `useNumberFormat`, or `useFigures`, never `Intl`
  with the browser's default
  ([The language shown](docs/architecture/localization.md#the-language-shown)).
- Layout is written for both directions, with logical utilities only
  ([Both directions](docs/architecture/localization.md#both-directions)).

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
  meaning; it and the server's check both pass `spec/bot_command_pattern_vectors.json`.
- A spoiler is found by `remarkSpoilers` alone, reading each text as `markersOf` gives it
  (`markerText.ts`: a marker character written with a backslash or as a character reference is none,
  but for a table cell's `\|`). Every line of a message shown outside it (a notification's wording,
  a reply's line, a search result, a scheduled or held message's row) masks through `maskSpoilers`
  (`src/features/messages/maskSpoilers.ts`), never a pattern of its own, and whoever only needs to
  know whether a body can hold one asks `mayHoldSpoiler`; these and the server's
  `notification::spoilers` all pass `spec/spoiler_vectors.json`. A plugin that makes, splits, or
  joins text nodes before `remarkSpoilers` records where they were written (`extentOf`) and carries
  their markers (`sliceText`, `appendText`).
- A system notification says what the deployment says of the message (`AspenSync.notificationText`),
  read only once it is certain to be shown, within `SERVER_TEXT_WAIT_MS` and `ReadBudget`; past
  either, or from a deployment that says nothing, it says the app's own wording (`describe`), which
  names emoji and masks spoilers too.
- A switch or table over a generated union names every member (`Record<Union, …>`, or a `default`
  that is `satisfies never`) and says what a value this build's types lack shows as, since a newer
  deployment may send one (`kindActions`, `channelGlyphKind`).

## The GPUI client

`gpui/` is a second client, written in Rust on GPUI, and a Cargo workspace of its own: it is not in
the root workspace, so its commands run from `client/gpui`, and it builds with the toolchain
`gpui/rust-toolchain.toml` pins. [The GPUI client](docs/architecture/gpui-client.md) describes its
crates and what it shares with the TypeScript client. The root `AGENTS.md` applies to it as to the
servers; the rules above that name React, Tailwind, or a browser API are the TypeScript client's.

- **It reads files outside its workspace.** `aspen_client_api` is generated from `openapi.yaml` at
  the repository root, so it builds only once `pnpm codegen:regen` (or `codegen`) has written the
  schemas; `aspen_client_core` reads the catalogue in `packages/app/src/i18n/locales/` and the emoji
  picker's data that `pnpm install` lays out (in the languages `emojiData.ts` loads), `aspen_gpui`
  the palettes in `packages/app/src/styles.css`, its font test the Fontsource packages
  `pnpm install` lays out, and its icon tests `packages/app/src` and the installed
  `@phosphor-icons/react`. A change to any of them is a change to the GPUI client too.
- **Shared behaviour is held by vectors.** A change to what the store keeps, how a message's
  Markdown reads, where a spoiler is, or what a reply's line shows changes the vector file in
  `spec/` (`spec/store/`, `spec/markup/`, `spec/spoiler_vectors.json`,
  `spec/reply_preview_vectors.json`) and both clients in the same commit.
- **Its checks**, run from `client/gpui`, as CI's `gpui-client` job runs them:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo clippy --target wasm32-unknown-unknown --workspace --exclude aspen-desktop --exclude aspen-browser --features aspen-web/automation -- -D warnings
  cargo test --workspace
  ```

  The web build is linted without its tests, whose dependencies do not build for
  `wasm32-unknown-unknown`, and without `aspen-desktop` and `aspen-browser`, which are native alone.
  On Linux, GPUI needs fontconfig, FreeType, and xkbcommon's development files (with its X11 half),
  and the app's tests need Noto Color Emoji (`fonts-noto-color-emoji`), which its font fallback
  names.

- **The browser helper** (`gpui/browser`, `aspen-browser`) links CEF, whose binary distribution its
  build downloads (about 300 MB) and whose C++ wrapper it builds with CMake and Ninja. Set
  `CEF_PATH` to a directory outside the tree, where the download survives `cargo clean`. Its tests
  run Chromium sandboxed, which on Ubuntu 24.04 needs unprivileged user namespaces allowed. The app
  finds the helper beside its own executable, or at `ASPEN_BROWSER`; the drivers `browser`,
  `player`, and `plugin_view` use the one cargo built (`cargo build -p aspen-browser` first), and
  mute it (`ASPEN_BROWSER_MUTED`), since the pages they play are real ones.

- **The forks** in `gpui/forks/` are workspaces of their own, so `cargo test --workspace` does not
  run their tests; run them from each fork's directory as `gpui/forks/README.md` says, with the
  client's `Cargo.lock` copied in, whenever a fork changes. A fork changes as little as it can and
  marks each change `Aspen fork:`.
- **Android.** `python3 android/build.py [--abi x86_64] [--abi arm64-v8a] [--release]` builds the
  APK (`android/project/app/build/outputs/apk/`) with cargo-ndk and Gradle; it needs the Android SDK
  with the NDK version it names, cargo-ndk, a JDK 17 or later, and the two Android Rust targets.
  `aspen-android` is an empty library on any other target, so the checks above build it everywhere
  but never compile the platform: run `build.py` after changing `android/` or
  `forks/gpui_platform_android`, as CI's `gpui-android` job does, and try the APK on an emulator.
- **The screens driver.** `cargo run -p aspen_gpui --example screens -- <origin> <directory>`
  registers two accounts on the deployment at `<origin>`, seeds a community between them, and saves
  each screen it drives as a PNG, drawn by GPUI's offscreen renderer with no window. The deployment
  must allow registration without an invite: a development deployment of your own, on ports of its
  own (`http://127.0.0.1:<port>`). `--example register -- <origin>` seeds the same and prints both
  accounts' names, the owner's first, for a driver outside Rust (the web build in a browser) to sign
  in with, and `--example crowd -- <origin> <count>` registers a community of so many.
  `--example composer -- <origin> <directory>` drives the message box the same way, as a member who
  does not own the community, with the owner typing from a session of its own, and checks what the
  deployment holds after each send. `--example composer2 -- <origin> <directory>` drives its emoji
  (colon completion, the emoji keyboard, and the picker in a popover) and scheduling, checking the
  emoji sent and what the deployment holds scheduled. `--example editor -- <origin> <directory>`
  drives editing a message (its tags and custom emoji read back, emoticons, the emoji keyboard, the
  length limit), the box's name and placeholder, the suggestion list's active descendant, Reply's
  focus, tags drawn as chips only where they count, a message held for a file the app closed on
  taken back into the box, the draft kept as the app quits, and the community settings' Emoji tab,
  checking what the deployment holds after each. Drivers find a message box through
  `support::drive::message_box` and its helpers, by the conversation it belongs to, never by its
  placeholder; `app/tests/drivers.rs` refuses such a lookup.
  `--example moderation -- <origin> <directory>` drives managing a community (channels, settings,
  roles, bans) as its owner, and what a member is and is not offered, reporting a message among it,
  checking what the deployment holds after each. `--example links -- <origin> <directory>` presses
  links in messages and hands the app `aspen://app` links, and saves where each leads, checking the
  address the web build's page would show at a message, a channel, and a thread.
  `--example back -- <origin> <directory>` sends the platform's back gesture from place to place on
  one pane, over the sign-in screen, and between two accounts, checking where each leads and that it
  is left to the platform where they end. `--example older -- <origin> <directory>` runs the app
  against a deployment built from an earlier commit: it reads and writes a channel, and saves a role
  with a permission that deployment lacks, checking that its refusal is shown and every edit is
  kept. `--example joining -- <origin> <directory>` joins and makes communities, opens invites, and
  manages a community's invites, reading their QR codes back from the screen.
  `--example polls -- <origin> <directory> <operator command…>` drives polls (opening one from the
  box, voting, write-ins, the voters dialog, closing) and the join and growth notices, the
  deployment's large-community threshold set to two members while it runs.
  `--example personal -- <origin> <directory>` drives the activity feed's tabs and filters, Mark all
  read, and the saved messages, checking what the deployment holds after each.
  `--example settings -- <origin> <directory>` drives Settings' sections by the keyboard alone: the
  list's keys, each section's Tab stops counted and held under a limit, every hint, the search
  taking the focus to a setting, what Settings give back as they close, and one pane with its way
  back and the back gesture, right to left too.
  `--example settings_search -- <origin> <directory> <operator command…>` drives the settings
  search's jumps: the dashboard's (its role granted by the operator command, as
  `--example dashboard` does), in English, the accented pseudo-locale, and right to left, then
  Settings' and one into Sign-in and security, checking where each lands, what it focuses, its
  outline, and that closing the surface gives it up. `--example profiles -- <origin> <directory>`
  drives people's cards from each place they open, blocking from one (its confirmation brought into
  view as it appears), editing the caller's profile and picture, their presence, and each setting,
  among them the pseudo-locales and more contrast, checking what the deployment holds after each.
  `--example panes -- <origin> <directory>` drives how the panes beside a channel share the window,
  its header's buttons clear of its name at each width. `--example fonts -- <origin> <directory>`
  drives Settings' Fonts on Linux, its library kept in `<directory>/library`: files added through
  the file picker and refused by name, a family chosen for text and one for code, the system's text
  size doubled, a family removed, and the app opened again before sign-in with the choices applied
  and a stale one forgotten. `--example dashboard -- <origin> <directory> <operator command…>`
  drives the Administration Dashboard as an administrator it gives the deployment's top role,
  running the operator command (for Ultra Lite, `aspen-ul --data <data> --runtime <runtime>`) for
  `admin grant` and `admin allow` (what it allows is denied again as it ends, a panic's unwinding
  too, so drivers can share a deployment in any order): the directories, bans from the deployment,
  taking a community down, developer mode and the ID wizard, the moderation log, reviewing and
  resolving reports, and report categories, with an account holding no role offered none of it.
  `--example dashboard2` takes the same arguments and drives the rest: the overview's charts, the
  server fleet and its voice servers, jobs, and file transfers. `--example dashboard3` takes them
  too and drives the newsletter (a draft saved, changed, tested, and deleted, never sent),
  federation (a deployment found, checked, its note changed and cleared, its lists shown, and
  forgotten), and identity providers (an address copied and a provider that cannot be reached
  refused). `--example bots` takes them too and drives bots from Settings' developer mode: one made,
  its token shown once and copied, a new token, made public, its profile edited, the offer's picker
  opened, its add link with a permission it suggests posted and followed to add it to a community
  and opened as an `aspen://app` link, and deleted after asking, checking what the deployment holds
  after each. `--example commands -- <origin> <directory>` drives bots' commands in the message box:
  two bots it makes publish their commands, and a member picks one, types an argument its pattern
  refuses, picks a person as one, is refused a name both bots answer, and sends, checking what the
  deployment holds after each. `--example integration -- <origin> <directory> <operator command…>`
  drives what joins one area to another, giving its account the top role and Ban users as the
  dashboard driver does: Settings' search opening Sign-in and security and Email on a part of each,
  Email's address, verification (by the code it reads from the Mailpit at `MAILPIT`, on a deployment
  that sends mail), and preferences, Enter in each kind of dialog, and a person's menu copying their
  id and banning them from the deployment. `--example menus -- <origin> <directory>` drives the
  context menus: a tag's person menu and its card, a link's items, a menu near the window's bottom
  turning above its point, Copy over a selection, Shift's press and the message box's own menu, the
  Roles submenu giving and taking a role while it stays open, the channel menu's order and its
  Channel mana dialog, and a DM's menu joined with its person's, checking what the deployment holds
  and the clipboard after each.
- **The budget driver.**
  `cargo run --release -p aspen_gpui --features loopback-http --example budget -- <origin> <directory>`
  fails when input waits past 50 milliseconds while a channel opens, pages land, or focus moves
  between rows, or when a window of messages holds more memory than it may (the GPUI client's The
  message list says how it measures). An unoptimised build is several times slower and is refused.
  Run it with nothing else busy: it leaves out the time the processor was taken from it, but not
  what sharing the caches costs.
- **The screens that fail driver.**
  `cargo run -p aspen_gpui --example route_error -- <origin> <directory>` breaks each of the app's
  screens, and dialogs one over another, on purpose and checks the rest of the window goes on (the
  GPUI client's A screen that fails to draw).
- **The skeletons driver.** `cargo run -p aspen_gpui --example skeletons -- <origin> <directory>`
  holds reads back and checks the skeleton each place shows meanwhile, its size, and that it goes
  once the answer comes.
- **The web build's driver.** `node gpui/web/drive/check.mjs <origin> <directory> [scenario…]` (from
  `client/`) drives the web build in headless Chromium, as `pnpm install` lays Playwright out, and
  exits non-zero when a scenario of `web/drive/scenarios/` fails. The deployment at `<origin>` must
  serve a build made with `python3 gpui/web/build.py --automation` (for Ultra Lite, `web-client` in
  its `--runtime` directory). The canvas tells a browser nothing of what is on it, so the driver
  finds controls in the app's own accessibility tree, which `--automation` exports, and presses them
  with the page's pointer and keys. What a screen reader is handed is checked against that tree:
  `mirroring` that each node is an element of its role, name, and states, where it is drawn, at any
  zoom; `acting` that presses, focus, values, and an input method's text go each way; `hearing` what
  a live region adds; and `auditing` every screen by axe's rules. `calling`, `watching`, `sharing`,
  `in_step`, `keeping_up`, `ringing`, and `transferring` join two pages in one call, each with a
  microphone that plays a recording, and require each to play what the other says, to draw the
  other's camera and screen (the camera a known picture, read back from the page's pixels, on WebGL
  and on WebGPU), picture and sound to stay in step, a machine too slow for a video to drop its
  frames rather than hold up a key press, a DM to ring, and a file to arrive whole. `embedding` and
  `plugin_view` hold the pages the app shows to their place, their frames, and the pointer and the
  keyboard where they show, and `playing` plays a message's sounds and videos. `touching`,
  `reaching`, `filling`, `keyboards`, `fitting`, `dragging`, `reordering`, `drawer`, and `gallery`
  are a finger's alone, on a page opened as a phone's (`touch.mjs`): the sheets a held message and a
  picker open, right to left too, and Enter in the message box; what hovering shows a mouse drawn
  outright; a large dialog filling the screen; the message box on the phone's keyboard and the emoji
  keyboard in its place, the page made to look as a keyboard leaves it; every screen held either
  way, each control answering a finger over 44px and nothing beneath a notch or off the sides; the
  messages under a finger, dragged, thrown, and stopped; a community, a channel, and a row of Layout
  held and carried to a new place, and one dragged by the mouse; the member drawer drawn out and
  away; and the gallery's pictures swiped and zoomed. `paging` joins a phone's page and a computer's
  in one call and holds the phone's call bar to two rows, its files to a dialog the bar opens, and
  its call to pages a finger swipes between, each person's marks on their tile. `crowding` fills a
  phone's call with more people than a page holds, and than are drawn (`crowd.mjs`, who have no app
  but a peer connection each), and turns their pages every way there is, right to left too, and
  holds a group DM's to whom it rings. `going_back` goes back and forward by the browser through the
  places a phone shows one at a time, and beside the sidebar. `plugin_view` and part of `auditing`
  and `fitting` need the operator command, as `ASPEN_OPERATOR`, and the first the `wasm32-wasip2`
  target, since it builds `plugins/calendar`. A change to `web/`, to `accesskit_dom`, or to what the
  app does only on the web, runs it.
- **The accessibility driver.**
  `cargo run -p aspen_gpui --example a11y -- <origin> <directory> [operator command…]` audits the
  screens a screen reader on Linux reads through AT-SPI, as the TypeScript client's axe audit does
  its pages (The GPUI client's Accessibility says what it holds; Email and password reset only where
  the deployment sends mail), and exits non-zero on a violation. Given the operator command as the
  dashboard driver is, it grants its account the deployment's top role, allows that role to review
  reports, manage their categories, and ban users, and audits the deployment ban dialog a person's
  menu opens and the dashboard's tabs too. It runs in a D-Bus session of its own and never reads the
  desktop's; it needs `dbus-run-session`, `at-spi-bus-launcher` (at-spi2-core), and Python's
  `gi.repository.Atspi`. `--example read_aloud -- <origin> <directory>` needs the same, and reads a
  long channel's messages through AT-SPI, those out of view too.
- **The macOS accessibility driver.** `cargo run -p aspen_gpui --example ax -- <origin> <directory>`
  (on macOS) audits the first screens the Linux driver does, through the NSAccessibility objects
  AccessKit's macOS adapter makes, read in its own process from a view that is never shown, so no
  window opens and it needs no Accessibility permission: the sign-in screens, the conversation (with
  focus in its message box once signed in, and its message list a scroll area), a message's menu, a
  dialog, and each section of Settings (with the headings a section has, each of its level). It
  exits non-zero on a violation of its rules (`support/ax.rs`), a role VoiceOver does not know and a
  heading that says no level among them. The deployment is as the Linux driver's.
- **What Orca says.** `python3 gpui/desktop/linux/orca/check.py <origin> <directory> [screen…]`
  (from `client/`) drives the desktop app with keys while the Orca screen reader reads it, and
  judges by what Orca says, not by the tree: every stop of Tab, and of the arrows in lists, menus,
  and tabs, must be said with its name, its description, and the text drawn in it, a slider by the
  value drawn beside it as it moves, each kind of message in the words posted, a screen as well on
  coming back to it as at first, and Settings in a language written right to left too; a warning
  libatspi logs (a signal it cannot read, as a stale cache shows) fails the screen it came on. A
  full run takes about twenty minutes. The deployment at `<origin>` must be on loopback and allow
  registration without an invite; the app is
  `cargo build --release -p aspen-desktop --features loopback-http`'s. It runs in a sandbox of its
  own (`nested/sandbox.py`), so no window opens, nothing sounds, and an Orca already running is left
  alone; `<directory>/transcript.txt` holds every key and what it made Orca say. It needs Orca 51 or
  later, KWin 6, `libei`, bubblewrap, at-spi2-core, Speech Dispatcher, and Python's `dbus` and `gi`.
  Without one it says so and checks nothing, which `ASPEN_ORCA_REQUIRED` makes a failure. A change
  to what a message's row is named, to where Tab or the arrows go, or to the `accesskit` forks runs
  it.
- **The Linux desktop shell.** `python3 gpui/desktop/linux/shell/check.py <origin> <directory>`
  (from `client/`) runs the same release app on a desktop of its own in the same sandbox, where the
  check is the panel (a StatusNotifierWatcher), the notification server, and a PipeWire whose two
  speakers are null sinks it records, and fails where a behaviour of the shell is missing: the tray
  icon a panel started after the app shows, and its menu; closing the window hides it, telling so
  once; the icon and the menu show and hide it; a second launch hands its `aspen://app/…` link to
  the one running; the chime, and the sounds of a deployment lost and found, play on the speaker
  chosen for notifications alone; Settings writes, removes, and reads back the XDG autostart entry,
  which starts the app hidden; the window gives KWin its icon over xdg-toplevel-icon-v1 each time it
  shows; Quit Aspen ends it and takes its icon away, and SIGTERM ends it. It takes about a minute,
  and `<directory>/transcript.txt` says what each screen did. The deployment is as the Orca check's.
  It needs KWin 6, `libei`, bubblewrap, at-spi2-core, PipeWire with WirePlumber and
  `pipewire-pulse`, `pactl` and `parecord`, and Python's `dbus` and `gi`, not Orca; without one it
  says so and checks nothing, which `ASPEN_SHELL_REQUIRED` makes a failure. A change to
  `desktop/src/`, to `aspen_gpui::background` or `sounds`, or to the `gpui_platform_linux` fork runs
  it.
- **Calls.** Calls need the WebRTC library `scripts/webrtc_build.py build --platform linux` builds
  into `target/webrtc/linux-x64/` at the repository root (about a minute and a half once the Android
  checkout is there); without it `aspen_client_webrtc` builds without calls, and its loopback test
  (`cargo test -p aspen_client_webrtc`) is not compiled.
  `cargo run -p aspen_gpui --example call_audio -- <origin>` registers two accounts who join a voice
  channel's call on the deployment's voice server, each with a tone for a microphone, and checks
  each plays the other's tone and sees the other speaking. `--example calls -- <origin> <directory>`
  drives the app's calls the same way, with the second account in the call from an engine of its
  own: who is in the call from the sidebar, joining by pressing the channel, the call bar, mute and
  deafen, a person's volume and Mute for me, and leaving, checking what each side plays and sees.
  `--example call_moderation -- <origin> <directory>` drives blocking someone in a call, server
  muting and removing them from the participant menu, the Muted in calls list, being muted and
  removed by the owner, and joining and leaving from a voice channel's menu.
  `--example dm_calls -- <origin> <directory>` drives a DM's calls and rings against a caller
  ringing the app from an engine of their own: declining, a ring left to run out, accepting, and the
  app ringing them, checking the ringtone and the dial tone by what the app plays.
  `--example call_files -- <origin> <directory>` drives the files of a call against a deployment
  that relays transfers: receiving directly and through the relay, offering, withdrawing,
  cancelling, a blocked person's offer, and a failed receive, checking each received file's bytes.
  `--example share_portal -- <origin> <directory>` shares from a voice channel's header on a private
  D-Bus bus (`dbus-daemon`), with no portal there and with one of the driver's own whose picker is
  closed, answered with a screen (which needs `pipewire`, `pw-link`, and GStreamer's
  `pipewiresink`), left open as the call is left, that fails, and that crashes while its picker is
  open, and checks what is said of each and that sharing is offered again. On Linux,
  `--example h264 -- <origin> <directory> <libopenh264 .so.bz2>` drives H.264's question both ways,
  Settings' entry (a download refused, tried again, removed), and the players it feeds, serving the
  copy of Cisco's release it is given from a listener of its own, so it never downloads from Cisco.
  `--example capture -- <origin> <directory> <aspen-capture> <work>` shares a game's sound beside
  the app's picture through the capture helper and a PipeWire daemon of the driver's own.
  `--features automation --example gamecap -- <origin> <directory> <aspen-capture> <clip>` shares
  the test pattern, a clip the helper (built with `--features libobs`) captures and sends on a
  connection of its own, and measures at the far side how far its sound is from its picture: once
  the far side has a sender report of both, which must be within 2 s of the picture's first packet,
  every beep must be at most 45 ms ahead of its flash and 125 ms behind. libobs needs a display, so
  the driver starts a `kwin_wayland --virtual` of its own, in a runtime directory and on a D-Bus bus
  of its own. The clip is grey, with a white flash on the first three frames of each second and a 1
  kHz beep of 50 ms at the start of each (`ffmpeg -f lavfi`'s `color` and `geq` for the picture,
  `aevalsrc` for the sound).

## Verification before handing work back

```sh
npm run format && pnpm typecheck && pnpm lint && pnpm test
```

`npm run format` runs after every change to a client file or to any Markdown file (see Before
handing work back in the root `AGENTS.md`). Run `pnpm e2e` when a change touches the login flow, the
layout, or anything the Playwright specs cover; [Testing the client](docs/development/testing.md)
says what the suite runs, the stubbed world specs sign in to, and how to run the WebKit projects
where WebKit has no build.
