# Layout and touch

The panes and bars every screen is built from, how phones show one pane at a time, the member
drawer, touch, toasts, and what stands in while something loads.

## Resizable panes

The channel list (and the DM list in its place), the member list, and the thread panel are
`ResizablePane`s (`src/features/layout`): each has an edge, a `separator`, that the reader drags,
moves with the arrow keys (Shift for bigger steps, Home and End for the bounds), or double-clicks
(or presses Enter on) to reset. The width is a device preference per pane (`paneSizes.ts`:
`layout.<pane>.width`), kept when a drag ends and read within the pane's bounds. Each is kept with
its pane's layout version, and a width kept under another version is ignored, so an update that
changes a pane enough to need it raises that pane's version and resets it alone; otherwise widths
are left as the reader made them. On one-pane screens a pane fills the screen and has no edge.

## Sidebars and bars

Every list sidebar, the channel list's and the DM list's, is drawn by the same two pieces:
`SidebarHeader` (its title and plain icon buttons, `headerIconButtonClass`, spaced so their touch
areas never overlap) and `SidebarFooter` (the call bar and the user bar).

The bar at the head of every pane (`SidebarHeader`, `ChannelHeader`, `DmHeader`, the thread panel's)
takes `pane-head-height` (`styles.css`) and centres what it holds, so the rules under bars side by
side meet in one line, as the user bar's and the composer's do at the foot (`composer-foot-height`,
added up from the `--composer-*` properties the composer is drawn with, so size the composer through
them); a new pane's bar takes it too.

A page of its own beside the community rail (the Administration Dashboard, activity, saved messages)
is a `RailPage`, whose rail has the user bar at its foot and whose content scrolls only up and down.

## One pane at a time on phones

Phones get the same app, one pane at a time. Below Tailwind's `md` breakpoint, which `styles.css`
redefines as 48rem wide on a screen at least 30rem tall or with a mouse or trackpad, so a phone held
sideways keeps its one pane, a list (the channel list, the DM list) and a conversation never share
the screen: a conversation takes the whole width, the community rail included, and its back link
leads to the list. Layout choices made in code use `useMediaQuery(MEDIUM_SCREEN)`
(`src/features/layout/useMediaQuery.ts`) so they agree with the class names; `CommunityIndex`, for
one, opens the first channel only on a wide screen, since on a narrow one the index is the channel
list.

## The member drawer

Below Tailwind's `lg` breakpoint, where there is no room for the member list beside a channel, it is
a drawer over the channel instead (`Drawer`, `src/features/layout/Drawer.tsx`, a modal at the inline
end, or at the bottom for a sheet): the channel header's members button opens it, and a finger
swiping across the channel toward the inline start draws it out and back toward the end puts it away
(`useSwipe`, `src/features/layout/useSwipe.ts`). It follows the finger and, as the finger lifts,
goes the way it was thrown or, if it came to rest, whichever way it is more than half; where motion
is reduced it fades in and out in place. A finger moving mostly up or down, or across something that
scrolls sideways, is left to scroll, and a swipe's moves stop at the swipe, so the message list,
which follows a finger itself on iOS, does not move with one. The Android back button puts the
drawer away.

## Touch

Nothing may depend on hover, which a touch screen does not have. A control revealed on hover is also
revealed by focus, or offered another way on a touch screen; otherwise a control is shown outright
with `pointer-coarse:`.

### A message's actions

- **With a pointer**, a message's actions (`MessageActions`, icons at `ACTION_ICON`) show on hover
  or focus, in a bar positioned out of the layout and rising over the message before (as far as the
  top of the list or the row's container leaves room), so the header stays one line of text tall and
  the body sits right under it. The bar is built only for the rows in use, the one under the pointer
  and the one holding focus (`useRowEngagement`), and every other row keeps one unseen button in its
  place that hands focus on to the actions (`ActionsStandIn`).
- **On a touch-only device** (`TOUCH_ONLY`), a long press on the message (`useLongPress` from
  `react-aria`, the one hook taken from it, since the components package has no long press) opens
  them in a sheet sliding up from the bottom over a darkened screen (`MessageActionSheet`, a
  `Drawer` at the `bottom` edge, which a finger pulls down to put away), with a tap felt in the hand
  in the apps (`haptics.ts`, `@capacitor/haptics`). The actions are a list of icons with their names
  beside them (`MessageActions` given `open`, each through `IconAction`), and above it the quick
  reactions, the reader's five most used emoji (`useFrequentEmoji`, topped up by `quickReactions`'
  defaults) and an unnamed Add a reaction button, which is not in the list again, then when the
  message was sent. The press owns the message there, so the browser's text selection is off on it
  and Copy text is among the actions. Every action closes the sheet: the ones that open something
  (the reaction picker, who reacted, delete) open it in the sheet's place, as `MessageItem`'s own,
  since a sheet or dialog inside the sheet would go with it (`MessageSheet`,
  `ReactionPickerOverlay`, `ReactionsDialog`, `DeleteMessageModal`).

### Emoji pickers

Every emoji picker (a reaction's, a poll option's, a status's) opens through `EmojiPickerOverlay`
(`src/features/emoji`): on a touch-only device a sheet from the bottom like the actions', the picker
filling its width in whole rows of emoji, its search left unfocused so the keyboard does not rise
over them; elsewhere a popover by its button.

### Touch areas and the screen's edges

Small icon controls take `tap-target` (`src/styles.css`), which widens what a finger can hit to 44px
on a touch screen without moving anything; controls side by side are drawn larger with
`pointer-coarse:` instead, so their areas do not overlap. The app pads itself by the safe-area
insets, since the page is laid out under a notch (`viewport-fit=cover`); a modal's overlay sits
outside `#root` and pads itself the same way (`overlay-inset`).

## Toasts

Something done and done with, where nothing on the page will say so (text copied), is said in a
toast: `toast(text)` (`src/features/layout/toast.ts`, React Aria's toast queue) from anywhere, shown
by `Toasts` for a few seconds, dropping in over the top of the channel's messages (`ChannelScreen`,
and the thread panel's own where it is the whole screen); the root mounts a `fallback` region fixed
to the top of the page, shown only while no channel's region is mounted, so a toast sent from the
channel list or a dialog opened there still shows, once.

## Skeletons

Whatever waits on the network stands in skeleton meanwhile (`Skeleton` and `LoadingLabel`,
`src/features/layout/Skeleton.tsx`, and the shaped ones in `ScreenSkeletons.tsx` and
`MessageSkeleton.tsx`), sized like what it stands for, or a conservative guess where that cannot be
known, so nothing moves when it arrives; it pulses gently, still where the reader asks for less
motion, is hidden from assistive technology, and the region says it is busy and names what it waits
for.

A record fetched on demand is waited on only until the server says it does not exist
(`RecordStore.missing`, `markMissing`, on the topic its record would come on; `useUserLoading`,
`useIconLoading`, `usePollLoading`), so a skeleton never stands forever and "unknown" or
"unavailable" never flashes before the record arrives; people are named through `PersonName` and
`PersonAvatar` for that. The mark goes when the record is installed after all, and every mark, with
every link found unavailable, goes when the server says the caller's access grew
(`RecordStore.forgetRefusals`, see [Roles and permissions](roles-and-permissions.md)), so what shows
one asks again.

A picture keeps its room while it loads: an uploader measures it (`measurePicture`) and the
attachment records its width and height, a link preview's picture carries the size the server read
from its header (`imageWidth`, `imageHeight`), and a picture without either keeps a conservative
box.
