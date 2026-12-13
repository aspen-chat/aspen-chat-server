# Motion

How the app animates, how fast, and what moves.

## Durations and the reader's speed

Every animation and transition takes its duration from the tokens in `styles.css` (`--motion-fast`,
`--motion-base`, `--motion-slow`, `--motion-highlight`), which scale with the account preference
`MOTION_SPEED` (`look.motionSpeed`, 0 for off to 2 for twice as fast, set by `MotionSpeedSlider` in
Settings, Appearance): `useFollowMotionSpeed` writes `--motion-scale` on `<html>`, and
`data-motion="off"` there stops every animation and transition but those marked
`data-motion-essential`. Tailwind's `transition-*` utilities take the scaled duration too.

At normal speed most take 200ms or less (`--motion-base`), a panel's slide 270ms, and a highlight
1.6s. A device set to reduce motion keeps fades and drops travel and growth (the distance and scale
tokens go to nothing). Code that moves things itself reads `useMotion` (off, reduced, scale).

## The utilities

- `motion-backdrop` and `motion-dialog` for modals (every modal has them through `overlayClass` and
  the modal classes).
- `motion-rise`, `motion-drop`, `motion-fade`, `motion-grow`, and `motion-from-end` for things that
  appear.
- `motion-pop` for something that changed, and `motion-flash` for a message gone to.
- Every popover, menu, select list, and tooltip moves by one rule on `[data-placement]`, so a new
  one needs nothing.

## What moves

- Modals and overlays.
- Messages that arrive while shown (`RecordStore.arrivedAt`), never history.
- The space of a message deleted while shown closing (`useDeparting`, `RecordStore.departedAt`, and
  `DepartingSpace`, which starts closing on the first frame after the render that made it, so a slow
  render does not use the animation up unseen).
- A message gone to flashing.
- Reaction chips and mention badges popping as they grow (`useGrowthKey`).
- Channels revealed by unfolding a category, and communities of a folder opened here, dropping in.
- Rows gliding to new places when an order changes (`useReorderGlide`).
- The thread panel and member list sliding in, and the member drawer sliding out and back.
- Call tiles, the composer's files (with an upload progress bar, from `uploadAttachment`'s
  `onProgress`), the sync banner, and the Jump to latest pill appearing.
- Speaking rings fading.
- The typing indicator's dots lighting in turn.
