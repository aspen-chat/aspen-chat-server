# Icons

The app's own mark, drawn for every platform, and the icons inside the app.

## The app's icons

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

## Icons inside the app

Icons come from `@phosphor-icons/react` (MIT, imported by their `…Icon` names, tree-shaken). One
Phosphor lacks is drawn from Phosphor's own geometry, in all six weights, into `src/icons/` as a
Phosphor icon on its `IconBase`, by a script that first checks its drawing of the original against
Phosphor's: `HeadphonesSlashIcon` (a deafened call), by `scripts/headphones_slash.py`, which also
writes it as SVG files for the GPUI client (`gpui/icons/drawn/`), laid out as Phosphor's own. Emoji
reactions use `emoji-picker-react` with native glyphs, loaded lazily by
`src/features/messages/Reactions.tsx`; it fetches nothing.
