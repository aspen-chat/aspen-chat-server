# The screen picker

Screen sharing on the desktop shell always goes through a picker. In Electron, `getDisplayMedia`
works only because the main process answers it in `setDisplayMediaRequestHandler`
(`packages/desktop/src/main/index.ts`).

| Where              | Picker                       |
| ------------------ | ---------------------------- |
| Wayland            | The desktop portal's.        |
| macOS 15 and later | The system picker.           |
| Everywhere else    | `SourcePickerDialog`, below. |

## `SourcePickerDialog`

1. The main process lists every screen and window with a thumbnail, and each window's application
   icon where it has one (a screen has none).
2. The renderer shows `SourcePickerDialog` (mounted in `RootLayout`).
3. It answers over the `displayPicker` bridge with the chosen source and, on Windows, whether to
   take the system's audio along.
4. Dismissing it answers with nothing, and the share does not start.

## A share that does not start

The main process answers a dismissed picker (or portal) and a failure alike with no source, and
Electron refuses the page's `getDisplayMedia` with one `AbortError`, "Invalid capture constraints",
either way. So the main process notes which it was for the asking page, and the call's media in the
desktop app (`desktopShareMedia`, `packages/app/src/api/desktopShareMedia.ts`, given to every
`AspenSync`) asks once it has been refused (`displayPicker.refusal`) and throws the
`ScreenShareError` it was: `denied`, which the call keeps as its `shareError` and `ShareProblem`
shows nothing of, as for a browser's `NotAllowedError`, or `failed`.

See [voice media](../voice/media.md#screen-sharing) for what the share sends.
