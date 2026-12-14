# The message box and drafts

The message box (`Composer`) is where a user writes and sends messages. This page covers its layout,
replying to a message, the typing line above it, the length limit, messages held for their previews
or for a busy channel, messages scheduled for later, the mana bar, and drafts.

## Where it lives

| Part            | Code                                                                                        |
| --------------- | ------------------------------------------------------------------------------------------- |
| Message box     | `Composer`                                                                                  |
| Typing line     | `TypingIndicator`, `TypingDots`, `typingSentence`                                           |
| Length counting | `messageLength.ts`, `MessageLengthNote`                                                     |
| Held messages   | `HeldMessages.tsx`                                                                          |
| Unsent messages | `PendingMessages.tsx`; see [Sending while files upload](sending-while-uploading.md)         |
| Scheduling      | `ScheduleMessageDialog.tsx`, `ScheduleBar.tsx`, `ScheduledMessages.tsx`, `scheduleTimes.ts` |
| Mana bar        | `ManaBar.tsx`, `manaDrawnAt` (`@aspen/protocol`), `TopSendersDialog.tsx`                    |
| Replying        | `ReplyBar`, `composerTargets.ts`; the line above a reply is `ReplyLine`                     |
| Drafts          | `src/features/messages/drafts.ts`                                                           |
| Picks           | `src/features/messages/picks.ts`; see [Picks](tagging.md#picks)                             |
| Attaching files | `transferredContent.ts`, `DropZone`, `dropZoneContext.ts`, `src/api/keyboardContent.ts`     |
| Photos, camera  | `src/api/mediaBridge.ts`, the `AspenMedia` plugin in each mobile app                        |
| Emoji keyboard  | `EmojiKeyboard`, `useEmojiCompletion`'s `insert` (`src/features/emoji`)                     |
| Emoticons       | `emoticons.ts`, `useEmoticons` (`src/features/emoji`); the setting is `EMOTICON_EMOJI`      |

## Layout

- The box sits level with its buttons, all 42px tall.
- Send is an icon (a paper plane), so the box keeps the room. Left of it, at every width, a smiley
  opens the emoji keyboard (below).
- On a narrow screen, the other controls share one + button. Its menu offers, in the mobile apps,
  taking a photo, recording a video, and attaching a photo (each where the device has the screen for
  it; see Photos and the camera below), then attaching a file, making a poll (`CreatePollModal`,
  which the wide screen's own poll button opens too), and choosing when the message is sent
  (`ScheduleMessageModal`, as the wide screen's clock button does).
- The user bar (`SidebarFooter`) at the sidebar's foot is at least as tall as the typing line and an
  empty box together (`composer-foot-height` in `styles.css`), at every message text size and
  spacing, so its top rule meets the typing line's in one line. The foot's rule, padding, box
  padding, and button size are custom properties (`--composer-*`) that the composer is drawn with
  (`composer-form`, `composer-box`, `composer-control`) and that height adds up, so a change to the
  composer's dimensions moves the user bar with it; `e2e/panes.spec.ts` checks the two rules meet.

### Enter

| Device                             | Enter                                                       | Sends               |
| ---------------------------------- | ----------------------------------------------------------- | ------------------- |
| A computer                         | Sends                                                       | Enter or the button |
| A touch-only device (`TOUCH_ONLY`) | Writes a new line, in the box and in a message being edited | The button          |

**Why:** a touch-only device's keyboard has no Shift+Enter.

### Placeholder

The box draws its placeholder itself, on one line, cut short with an ellipsis. The textarea carries
it as `aria-placeholder`. **Why:** the textarea's own placeholder would wrap and grow the box.

### Width

The box grows with what is written, up to its row's width and no further:

- It may shrink below its content (`min-w-0`).
- A word too long for the line (a link, say) breaks anywhere.
- The buttons beside it never shrink, so Send stays on screen however wide the text.

### When the list shrinks or grows

When the message list shrinks, as when a phone's keyboard opens, it keeps its bottom edge where it
was. It stays pinned to the newest message, or moves down by what it lost, so what is being answered
stays in view. When it grows again, what is in view stays where it is
([Keeping the view still](message-list/keeping-still.md)). The web app asks for the page to shrink
with `interactive-widget=resizes-content` in its viewport.

The iOS app does the same itself: its web view ends where the keyboard begins (`MainViewController`
in `packages/mobile/ios/App/App`), so the box sits on the keyboard with nothing between them.

- **WebKit's own following of the keyboard is turned off.** Left on, it scrolls the page up under
  the status bar to show the focused field.
- **The ⌃ ⌄ ✓ bar WebKit puts above a form's fields is hidden.** The app's fields are not a form to
  step through.
- **The home indicator's room goes while the keyboard is up.** The web view no longer reaches the
  indicator, so the system gives it no inset there.

Safari on iOS ignores `interactive-widget`: its keyboard is drawn over the page, which keeps its
height, and WebKit scrolls only the focused field into view. Modals therefore follow the part of the
page left visible (`theme/visibleArea.ts`, which sets `--visible-top` and `--visible-bottom`): their
overlay ends where the keyboard begins, so a dialog's buttons stay above it. `#root` drops the home
indicator's room while such a keyboard covers it.

### Below the box

The box keeps 4px below itself, and on a phone the home indicator's room below that. **Why:** the
box sits on the screen's foot, or the keyboard's top, as a phone's own messaging apps do.

### Jump to latest

The Jump to latest pill is offered while the window lacks the newest messages, and while the view is
at least a screen above the newest it holds (`farBack`), so a reader a few screens up in a channel
followed live has it too; within a screen of the bottom it goes. A window that is not at the latest,
whether loaded around a link or trimmed at its newer end, shows the jump control, which reloads the
newest page.

"Jump to latest" answers at once:

1. The pill keeps its own state, so a press repaints the pill alone, saying the newest are on their
   way.
2. The list then moves to the end of what it holds.
3. `AspenSync.loadLatest` follows any page already being read rather than settling for it.

## The emoji keyboard

The smiley left of Send opens `EmojiKeyboard`: the emoji picker (`EmojiPicker`, the one reactions
and poll options use, fetched on first use through `LazyEmojiPicker`) docked below the box, across
its width, where a phone's own keyboard would be. The message editor has the same, below the message
being edited.

- **What it offers:** every unicode emoji by category and search, skin tones, and the channel's
  community's own emoji in a section of their own (`useEmojiCompletion`'s `communityId`; a DM has
  none). See [Custom emoji](custom-emoji.md).
- **A pick** goes into the box where its caret is, in place of any selection, through
  `useEmojiCompletion`'s `insert`: a unicode emoji as its glyph, a custom emoji as `:name:`, as the
  colon completion writes them. The caret ends after it.
- **It stays open** until it is put away, so several can be picked in a row: by the smiley again, by
  Escape in the box (ahead of a reply being cancelled, or an edit) or anywhere in the keyboard. Each
  of those puts the focus back in the box. The box is made afresh for each channel, so going
  elsewhere puts it away too. On a touch screen it goes with the keyboard: a drag on the message
  list where the list scrolls itself (iOS) puts the keyboard away (`dismissKeyboard`,
  `src/features/layout`, which the box and the message editor listen to through
  `useOnKeyboardDismissed`), as a drag on a phone's own messaging apps does, and the box is left
  unfocused.
- **Height:** on a touch-only device, the height of its own keyboard in the same orientation, so the
  box stays where it is as one takes the other's place. `theme/visibleArea.ts` learns that height
  whenever the device's keyboard rises, from how much it takes off the page's height or covers of
  its foot, and keeps it between launches. Before the device's keyboard has risen once, it is 40% of
  the page's height. With a pointer it is 45% of the page's height, at most 360px. Every share is of
  the page's height with no keyboard taking from it, so opening it over the device's keyboard gives
  it its full height. The message list keeps its bottom edge as the keyboard opens, as it does for a
  phone's own.
- **Taking the phone's keyboard's place, nothing above moves.** While the emoji keyboard is below
  the box (`docked`), the page keeps its full height however much of it the phone's keyboard takes
  (`KeepsPageHeight`, and `data-docked-emoji-keyboard` in `styles.css`), and clips what lies outside
  the web view. The phone's keyboard coming or going then changes no layout: it covers the emoji
  keyboard or uncovers it.
  - Opened over the phone's keyboard, it is uncovered as that keyboard leaves.
  - Put away as the phone's keyboard rises (the smiley, Escape, or touching the box, each of which
    has the box take the focus before the keyboard is put away), its room stays, empty and as tall
    as that keyboard, for as long as the keyboard is up. It goes once the keyboard has gone, or
    after `HANDOVER_MS` when none rises, when the page's full height is its height anyway. Put away
    with the keyboard itself (`dismissKeyboard`), nothing holds the focus, no keyboard is coming,
    and the room goes at once. **Why not give the room up as soon as the keyboard covers it:** the
    page would change height then, with the web view, and WebKit lays the page out a step out of
    order with such a change and keeps the list's position from it.
  - **Why not follow the web view's size in styles instead:** WebKit lays the page out at the web
    view's new size before styles that follow the size are worked out. The list's position from that
    layout is kept, and it lands a keyboard's height off.
  - **Why a component of its own sets the page's height:** the page's height and the emoji
    keyboard's elements must change in one layout. React takes out a component's elements and runs
    its layout effects' cleanups in one step; any other way of setting the height lets the list's
    own effects read a layout between the two.
  - **The smiley gives the box its focus back without scrolling** (`preventScroll`). The box is in
    view; left to it, WebKit scrolls the whole page to show the box for a frame as the phone's
    keyboard comes.
- **Edge to edge.** Below the box it spans the whole width, with no frame or padding around it; a
  message being edited has it across the message. Its emoji run edge to edge too
  (`emoji-picker-fill` in `styles.css`), each glyph kept off the edge by its own cell. Its ground
  runs on under the home indicator, and the emoji stop above it.
- **On a touch-only device** it takes the phone's keyboard's place: opening it lets the box's focus
  go, so the phone's keyboard withdraws; a pick leaves the focus where it is; touching the box again
  puts the emoji keyboard away as the phone's keyboard rises. With a pointer, a pick returns the
  focus to the box at once.
- **Beside the form, not in it** (`MessageBox` holds the form in a local and draws the keyboard
  after it). **Why:** Enter in the picker's search would submit the form and send the message.

## Emoticons

Emoticons typed in the message box, and in the message editor, become emoji (`useEmoticons`, over
the pure `emoticons.ts`) while `EMOTICON_EMOJI` is on, which it is until the user turns it off under
Settings, Messages. It follows the account, on every device and every deployment they use.

- **Which:** `EMOTICONS`, a fixed list (`:)` → 🙂, `<3` → ❤️, `>:(` → 😠, and the rest), found
  longest first. `8)` and `B)` are not among them, since they begin numbered and lettered lists, nor
  `D:`, a drive.
- **When:** as the character after an emoticon is typed, if it is a space, a line's end, or
  punctuation, and the emoticon stands on its own (at the start or after a space, so `http:/` and
  `a:p` stay). Only one character typed at the caret converts: a paste, a deletion, or text put in
  by a completion does not. An emoticon left at the end, with nothing typed after it, becomes its
  emoji as the message is sent (`outgoing`), and the length shown counts it so.
- **Where not:** in code, as Markdown reads it (`inCode`, with `remark-parse`): a code span or
  block, or one still being written, which closing a run of backticks opened before the emoticon
  would make. Not over a pick, whose text stays as picked, and not on a command line.
- **Taking it back:** Backspace next, before anything else is typed or the caret moves, puts the
  emoticon back as it was typed, deleting nothing, caret where it was. It is heard as `beforeinput`
  (`deleteContentBackward`), which every keyboard reports, a phone's included, where `keydown` often
  names no key. The emoticon put back stays as typed while it stands in the box, even when the
  character after it is typed again: its span is carried along with the text as picks are
  (`retype`). That is the box's alone and is not kept with its draft.
- **Editing:** the emoticons a sent message holds when its edit opens stay as written; only what is
  typed into it converts.
- **Composing:** nothing converts while an input method is composing.

## Replying to a message

A message's Reply (its row of actions, its right-click menu, a phone's long-press sheet) makes the
next message sent a reply to it. The server's side is `docs/architecture/replies.md`.

- The box of each channel the reader may post in offers itself to the page (`useComposerTarget`);
  Reply is offered only where that channel has one, asked as the actions are built (`hasComposer`).
  A box starting a thread offers nothing, since it shares its channel's id.
- `ReplyBar` above the box names whom the reply answers, with a toggle to tag them (on at first;
  offered only where the reader may tag members and the message is not their own) and a way to stop
  replying. Escape in the box stops it too, after any completion list has had the key.
- The reader's focus goes to the box in an effect after the render that starts the reply, once a
  menu Reply was chosen from has given focus back. A phone's sheet holds focus until it has slid
  away, so its Reply waits for the sheet's `onClosed` (`afterClosing`).
- Sending passes `reply` to `AspenSync.sendMessage`, and clears it. A message deleted meanwhile is
  said to be in the bar, and the server refuses the send.
- Above a reply, `ReplyLine` shows the original's author (with `@` when the reply tagged them) and a
  line of its text (`replyPreview`: tags and custom emoji as names, each spoiler the message would
  hide as a word for one (`maskSpoilers`), fences dropped, then cut to length), which jumps to it
  (`JumpToMessageContext`, given by `MessageList`: in the window it is flashed where it is;
  otherwise a channel opens around it by its route, and a thread reads around it). A deleted
  original is said to be, as the link's state or a failed read of it finds. A reply always begins
  its author's group (`breakBefore` in `useGroupContinuations`).

## Who is typing

### The line

`TypingIndicator` shows who else is typing, on a line of its own just above the message box.
`Composer` puts it there whether or not the caller may write.

- It is a sunken band ruled off from the messages above it (`bg-surface-sunken`, `border-t`). Empty,
  it reads as part of the box rather than a gap in the list.
- It is in message text at the reader's message text size (`message-text`).
- It is kept one line tall (`h-[1lh]`) whether or not anyone is typing, so nothing moves when
  someone starts or stops.
- It is not a live region. **Why:** a live region would talk over the conversation at every start
  and stop.

### The words

| Typing       | Text                                                          |
| ------------ | ------------------------------------------------------------- |
| One person   | "_name_ is typing…"                                           |
| Two or three | Names joined as the language lists things, then "are typing…" |
| Four or more | "Several people are typing…"                                  |

- Names come through `PersonName` in the channel's community, joined by `typingSentence`.
- When the line runs out of room, each name is shortened, never the words around them, so it always
  says what is happening.

### The dots

`TypingDots` draws three dots beside the words, in the accent's colour. Each is lit and dimmed again
in turn, from the start of the line.

- The animation is `typing-dot` in `styles.css`, timed by the motion tokens, so it follows the
  animation speed.
- It is a fade alone, so it goes on where motion is reduced.

### Telling the server

- As its user writes, the box calls `AspenSync.noteTyping`, at most every `TYPING_REFRESH_MS`. It
  never does while `TYPING_NOTICES` is off.
- It calls `stopTyping` when the box empties, a message is sent, or the box goes.
- A draft the box opens with is not typing.

### Others typing

The stream tells of others only in channels the app says it shows typing for:

1. `useTypers` registers its channel with `AspenSync.watchTyping` while it is used.
2. Sync sends the open set as a `viewing` frame on every change and every `ready`, the latest opened
   first and at most the deployment's `viewingChannels` (`Limits`).

What it tells is kept in `RecordStore.typers` (topic `typing:<channelId>`):

- The user, and whoever they block on any deployment, are left out.
- Each person is kept for `TYPING_EXPIRY_MS` after their last word.
- They are gone at once when they stop or a message of theirs arrives.
- All of it is forgotten when the stream's connection drops.

For the server's side, see `docs/architecture/typing.md` at the repository's root.

## Attaching files

A file reaches the box by any of five routes, and each uploads at once (`upload`):

- **The attach button**, or the + menu's Attach a file, through the system's file picker.
- **Take a photo, Record a video, and Attach a photo**, in the mobile apps, through the system's
  camera and photo picker (below).
- **A paste.** `transferredContent` reads the clipboard: its files (a screenshot, a picture copied
  from a page, files copied in a file manager) are attached, and its text is written in where the
  user is writing, as the box writes any paste. The box leaves writing to the browser, so undo
  undoes it.
- **A drop** on the pane the box is in (`DropZone`, around the channel's column, a thread's panel,
  and each thread in the activity feed): its files are attached and its text written in where the
  user was writing. Text dragged within the box, or into it with no files, is left to the box, which
  puts it where it is dropped and moves it when it came from the box. While files are dragged over
  the pane, a dashed veil says they will be attached.
- **A keyboard on Android** inserting a GIF, a sticker, or an image (below).

What each route carries is all used where a message can use it:

- **Text that only names the files is left out.** A file manager puts a copied file's name or path
  (or `file:` URL) on the clipboard beside it; when every line of the text names one of the files,
  only the files are taken.
- **A file without a name of its own is named for the moment it came.** Browsers name image data
  `image.png` whatever it is, so a picture named `image.<ext>`, or a file with no name, is named
  `img_YYYYMMDD_HHMMSS.<ext>` (local time; `pastedImageStem`, and `pastedFileStem` for other files,
  in the user's language), its extension from its type (`timestampedName`).
- **Text too long for the message goes as a file** (see Counting length).
- **Where the user may not attach files**, files pasted or dropped are refused with a note saying so
  and naming the permission; the text is written in all the same.

### Seeing a file before it is sent

Pressing a picture's thumbnail in the box opens the gallery on it (`ImageGallery`, over the box's
pictures alone), from the file's own bytes (its object URL) or, for a draft's files restored from
the server, from storage, so a picture can be seen whole while it is still uploading. The gallery
covers none of them: they are the user's own, spoilers included. The dialog describing a picture for
readers who cannot see it (`AttachmentDescriptionButton`) shows the picture above the description,
in the box and in a message being edited.

### Photos and the camera

In the mobile apps, the box offers three of the system's own screens besides its file picker, each
opened at once, in this order (`MEDIA_SOURCES`): Take a photo, Record a video, and Attach a photo.
On a wide screen each is a button left of the attach button; on a narrow one, an item of the + menu
above Attach a file. Each is offered only where the user may attach files and the device has the
screen (`AspenMedia.sources`, asked once): the photo picker on Android where the system or Google
Play services provides it (`PickVisualMedia.isPhotoPickerAvailable`), and the camera where the
device has one and, on Android, a camera app answers the capture intent. A browser offers none of
them, since a page cannot ask its file picker for the photo library or the camera alone on every
browser, nor ask whether it has them.

- **Attach a photo** opens the photo picker for photos and videos, as many as the message has room
  for. The picker runs apart from the app and hands it only what was chosen, so the app holds no
  permission to read the device's photos. On iOS it hands them over in their most compatible form
  (JPEG and H.264), which every reader's device can show and the server can make previews of.
- **Take a photo** and **Record a video** open the camera. Android's capture intents give the shot
  to the device's camera app, which needs no permission of the app's own; Android refuses them to an
  app that declares the camera permission without holding it, as this one does for calls, so the app
  asks for it first. iOS lends no camera from another process, so the app's own camera access is
  asked for the first time it is needed. Neither app says why before the system asks: pressing the
  button is the reason. Where the camera is refused, the box says to allow it in the device's
  settings (`captureCameraDenied`).
- **Names.** What the camera takes has none, and Android's picker names what it hands over by its id
  in the device's media, so each is named for when it was taken (`photo_YYYYMMDD_HHMMSS.jpg`,
  `capturedPhotoStem` and `capturedVideoStem`): the moment it arrives for the camera's, and the time
  the picker says for Android's. iOS's picker gives each its name in the library (`IMG_1234`), which
  is kept.
- Each thing chosen or taken is copied into the app's cache, where the box reads it through
  Capacitor's file server and then releases the copy (`chooseMedia`); copies left behind are removed
  when the app next starts. A box gone by the time the user comes back from the screen attaches
  nothing.

### Keyboard content on Android

The web view offers a keyboard text alone in a `<textarea>`, so a keyboard's GIFs and stickers would
not reach the box. The Android app replaces Capacitor's web view with its own (`AspenWebView`, put
in place by the app's `capacitor_bridge_layout_main.xml`):

- While a message box that may attach files is focused, the page says so
  (`AspenKeyboardContent.setAccepting`, from `useKeyboardContent`), and the app restarts the
  keyboard's input so it reads that the field takes `image/*` and `video/*`.
- What the keyboard commits is copied into the app's cache (up to 64 MiB), since the keyboard's
  permission to read it ends with the insertion, and announced to the page with a `file:` URL.
- The focused box reads it through Capacitor's file server, attaches it as a file named for the
  moment it came, and releases the copy. Copies left behind are removed when the app next starts.

The app listens on the input connection rather than with the view's own content receiver
(`ViewCompat.setOnReceiveContentListener`), which would tell keyboards every field of the page takes
images and would take the web view's pastes and drops as well.

## Message length

| Limit                       | Value                                                 | Where                                                                                          |
| --------------------------- | ----------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| Text length                 | The deployment's `messageChars` characters (`Limits`) | `messageLength.ts`, `MessageLengthNote.tsx`                                                    |
| Nesting of quotes and lists | 32 levels                                             | `app::message::MAX_NESTING` on the server; `markdownLimits.ts` renders beyond it as plain text |

### Counting length

Length is counted as the server counts it: Unicode scalar values, in the text as sent, with tags and
custom emoji written out as references.

- Within the last thousand characters, the message box and the editor count beneath themselves
  (`MessageLengthNote`).
- Over the limit, they say by how much and what to do. Send and Save wait until the text is
  shortened.
- Text pasted or dropped into the message box that would take it over the limit is attached instead,
  as a text file named `message.txt` in the user's language, and the box keeps what it held. Where
  the user may not attach files, or the message already carries the most attachments it may, the
  text is pasted and the box says it is too long.

### Nesting

The server refuses text nesting quotes and lists more than 32 levels deep, with
`messageNestingTooDeep`. The message box shows it as it shows any refusal.

## Messages held for their previews

`AspenSync.sendMessage` sends with `mayHold`. A message whose picture or video is still having its
preview made is held by the server for up to twenty seconds from the upload.

1. The server answers `202` with the held message.
2. The store keeps it (`heldMessages`, topic `held:<place>`; see
   [Where a held message waits](#where-a-held-message-waits)).
3. The message box of that place shows it above itself, waiting (`HeldMessages.tsx`).
4. It ends with one of:
   - `heldMessagePosted`: the message itself arrives in the list by its own event.
   - `heldMessageFailed`: the box says why, and offers to send it again (`AspenSync.sendHeldAgain`)
     or let it go.

- The box clears as soon as the server has the message, held or posted.
- Held messages are read at bootstrap (`GET /users/@me/held-messages`).
- A dropped held message stays, on this device, until it is sent again or let go.
- A message sent while its files were still uploading is held too, but is shown at the foot of the
  list rather than above the box, through its preview's hold as well
  ([Sending while files upload](sending-while-uploading.md)). Dropped, it waits above the box with
  the rest, and sending it again waits for its files again.

### Waiting for a busy channel

A channel whose mana is spent (the server's `docs/architecture/channel-mana/`) holds what is sent to
it the same way, said so as waiting for the channel (`waiting: "mana"`):

- **What waits:** a message, a slash command, an edit that lengthens a message, a poll, or a reply's
  echo to its channel (`kind`). Each but a message is named in its row.
- **Answers:** `sendMessage` keeps a `202` as for a preview; `editMessage`, `createPoll`, and
  `echoReply` return `Edited`, `PollMade`, and `Echoed`, which say whether it was made or held.
- **Cancel:** a row waiting for the channel can be cancelled (`AspenSync.cancelHeld`);
  `heldMessageCancelled` removes it on every device.
- **Dropped:** after two minutes, or when its author may no longer post there. A message, an edit,
  or an echo can be sent again (`canSendHeldAgain`); a poll or a command is written anew.
- **Gone with its message:** an edit or echo waiting for a message that is deleted goes from the
  store with it.
- **Busy:** a channel with too much waiting answers `channelBusy`, which the box shows as any
  refusal. A refusal shown in the box goes once the last of the place's failed held messages is
  dismissed, sent again or let go.
- **Unchanged edits:** the editor closes without sending one (`MessageEditor`), so nothing waits for
  nothing.

### Where a held message waits

A held message's place (`heldPlace`) is one of:

| Place                 | When                                                                                                   |
| --------------------- | ------------------------------------------------------------------------------------------------------ |
| The channel           | Usually                                                                                                |
| `thread-of:<message>` | A dropped first reply whose thread went with it. `RecordStore` moves it there as the thread is removed |

`AspenSync.sendHeldAgain` sends such a first reply with `replyInThread`, making the thread anew (see
[Threads, DMs, and the system account](threads-and-dms.md#starting-a-thread)).

## Scheduling a message

The clock button (an item of the + menu on a narrow screen) chooses a time for the next message the
box sends, which is then scheduled for it rather than posted. The server's side is
`docs/architecture/scheduled-messages.md`.

- **When it is offered:** wherever the box sends, but not in a thread not made yet, since a
  thread-starting reply cannot be scheduled. It is never disabled: a time may be chosen before
  anything is written.
- **Choosing the time** (`ScheduleTimeForm`): an hour from now, tomorrow morning, the coming
  Monday's morning (left out when tomorrow is that Monday), each with its date and time written out,
  or a date and time of the reader's own, typed segment by segment in a React Aria `DateField` in
  the app's language (`@internationalized/date` holds its value; `localDateTime` and `toDate`
  convert). Mornings are nine o'clock on the reader's clock (`quickTimes`). The time is checked
  against the server's bounds (`timeProblem`: a minute to two years ahead) as it is set, and again
  as the message is sent, since the bar may have waited a while (`describeTimeProblem` words both).
- **The time chosen is held over the box** (`ScheduleBar`, the box's `scheduledFor`): "Scheduling a
  message for" and the time, with an X at its end that sends now after all and puts focus back in
  the box. While it is held, Send reads Schedule and shows the clock, and Enter schedules too. The
  clock button opens the dialog again on the time held (`initial`, the reader's own choice filled
  in), and setting one replaces it. The time is kept with the draft (`Draft.scheduledFor`), with
  text or files, so it waits through going elsewhere and a reload as the draft does.
- **Scheduling** (`AspenSync.scheduleMessage`) sends the text as Send would, tags and custom emoji
  written out, with the box's files and what it replies to, and empties the box, the bar with it.
  What cannot be scheduled is said in the box's own error line, and the bar stays for the reader to
  change the message or the time: a slash command, since a command is run when it is sent, a reply
  also to be shown in the thread's channel, and a time no longer far enough ahead.
- **What is scheduled here** is counted in one row above the box (`ScheduledStrip`, topic
  `scheduled:<channelId>`): how many are still to be sent, and apart, in the danger colour with a
  warning mark, how many could not be. Each count shows only when it is more than none, and with
  nothing scheduled the row is not drawn. Where the reader may no longer post, the row is still
  drawn above the note that says so.
- **The row opens the list** (`ScheduledList`), the soonest first. Each says when it is sent,
  "Waiting for mana" once its time came in a busy channel, or why it could not be sent, with its
  text, its files' count, and whether it is a reply. Each can be sent now, given another time (a
  second step of the same dialog), edited, or deleted; one waiting for mana is due already, so Send
  now is not offered for it.
- **Edit** takes the message back into the box (`AspenSync.unschedule`, then the box's own state):
  it is read with its files' records and deleted on the server, and its text, tags, files, reply,
  and time become what the box holds, so sending schedules it again. A time that has passed or is
  about to (a failed one's, one waiting for mana) is not held: the message is then sent now or given
  a time. It is refused while the box already holds something.
- **The store** (`RecordStore`) holds every scheduled message of the caller's, at most the server's
  hundred: read at bootstrap, replaced whole by `scheduledMessageChanged`, and let go by
  `heldMessagePosted`, `heldMessageCancelled`, and `heldMessageFailed`. A request's response fills
  in only a record the stream has not told of, and never one already posted or deleted.

## The mana bar

`ManaBar` lies along the top of the typing line, over it rather than taking room, so the
conversation never moves when it comes or goes.

- **Shown** once the channel's mana is below 60% of its maximum (`MANA_SHOW_BELOW`), or while
  anything waits for it (`queued`), and kept until it is full again, so it does not flicker around
  the threshold.
- **Labelled** at the line's end, over whatever of the typing line reaches there: "Channel Mana",
  or, while anything waits for the channel's mana (the frame's `queued`), "Channel Mana depleted,
  message priority queue in force", in the danger colour. That includes a long message waiting for
  the channel to recharge enough for it.
- **Levels:** the server tells them at most twice a second while the channel spends, as `mana`
  ephemeral frames for channels the connection views, and once as it starts viewing a busy one. The
  store keeps the latest of up to 32 channels (`RecordStore.noteMana`), by each frame's `at`
  (`ChannelMana.serverAt`), since frames from different API servers can pass one another on the way
  and an older one must not replace a newer, and forgets them all when the connection is lost
  (`forgetMana`).
- **Clocks:** a level is worked out from when this device received it (`ChannelMana.at`), by the
  device's own clock, never from the server's `at`: the two clocks may be minutes apart, which would
  show a short channel as full or hold the bar still.
- **Between levels** it fills steadily as the channel recharges, drawn 15 times a second
  (`manaDrawnAt`, `MANA_FRAME_MS`) with its width unrounded, with no frames from the server.
- **Read out** as a meter, its value a percentage.
- **View top senders**, an accent link beside the label, opens `TopSendersDialog`: who spent most of
  the channel's mana in the past hour (`AspenSync.topManaSenders`), up to 100, each with the mana
  they spent, read again every five seconds while open. Each sender the caller may ban
  (`useMemberModeration`) has a Ban button opening `BanDialog` set to delete their messages from the
  past hour (`initial`). The dialog stays open if the bar goes.

## Drafts

`src/features/messages/drafts.ts` keeps what is written in a message box and not sent:

- text, as written
- what was picked in it (tags, custom emoji, a command's arguments) and where
  ([Picks](tagging.md#picks))
- files already uploaded (one still uploading when the box goes is stopped, and is not kept)
- a thread's echo choice
- the message it replies to, kept only with text or files
- the time it is to be scheduled for, kept only with text or files

A draft waits in its channel, on this device, per account. It survives going elsewhere, a
notification opened, and a reload. It goes once sent.

### How drafts are kept

1. The Composer is keyed by its channel, so each box reads its own draft.
2. On every change it notes the draft in memory (`noteDraft`). `readDraft` reads memory first.
3. It keeps the draft in `localStorage` after a short pause, and at once when it unmounts or the
   page is hidden.

**Why the text is kept as written, with its picks, not as it would be sent:** reading references
back needs the names of what they name, which may not have loaded when a box opens, or may have
changed since. Picks read from storage are checked (`soundPicks`): what another version of the app
kept in another shape is left out, and its text stays text.

`e2e/drafts.spec.ts` checks the notification path.
