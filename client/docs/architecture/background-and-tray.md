# Running in the background

The desktop app keeps running without its window, so messages, notifications, and calls still reach
the reader. It is the Electron process itself that keeps running: the window is hidden, not
destroyed, so its page, its event streams, and any call go on as they were.

The GPUI desktop app does the same, on Linux and macOS so far, with its own window hidden in place
of a page; [the GPUI client](gpui-client.md) says how, under The shell around the app.

| Piece                                    | Where                                                              |
| ---------------------------------------- | ------------------------------------------------------------------ |
| The tray, hiding on close, open at login | `packages/desktop/src/main/background.ts`                          |
| The Linux autostart entry                | `packages/desktop/src/main/autostartEntry.ts`                      |
| The tray's words and the call it shows   | `packages/app/src/features/desktop/useDesktopBackground.ts`        |
| The choices in Settings                  | `packages/app/src/features/settings/DesktopSection.tsx`            |
| The bridge                               | `aspenDesktop.background` (`packages/desktop/src/preload`)         |
| The icons                                | `build/icon.ico` and `build/icons/32x32.png`, packaged as `tray.*` |

## The tray

On Windows the icon is in the notification area; on Linux it is a StatusNotifierItem, which KDE,
Cinnamon, XFCE, and GNOME with the AppIndicator extension show. Stock GNOME shows none. The icon
appears once the page has sent its words, since the main process holds no catalogue.

- Clicking the icon brings the window to the front.
- Its menu holds Show Aspen or Hide Aspen, by whether the window is shown; during a call, under any
  account, Mute microphone, ticked while muted and greyed out where the reader cannot unmute (a
  moderator's mute, or a channel they may only listen in); and Quit Aspen.
- The menu's mute sets the call's mute as the call bar's button does, and the call's next state
  comes back to tick it.

macOS has no tray icon: the app stays in the Dock, as it did, and the Dock brings the window back.

## Closing the window

On Windows and Linux, closing the window hides it while **Keep Aspen running when its window
closes** is on, which it is until the reader turns it off. The first time, a system notification
says where the app went; `told` in `background.json` remembers that it did.

- Quitting (the tray's Quit, a relaunch, the system shutting down or ending the session) closes the
  window instead. `before-quit`, `powerMonitor`'s `shutdown`, and the window's `session-end` on
  Windows mark the app as quitting.
- A close that does not hide asks the sending guard first
  ([sending while uploading](sending-while-uploading.md#when-the-page-goes)); a hide never does,
  since the page keeps sending. A close the reader refuses there ends the quit it was part of, so
  the next close hides again.
- Where the tray shows no icon, opening the app again (its second launch) brings the window back, as
  an `aspen://` link does.

## Opening at sign-in

**Open Aspen when you sign in to this computer** starts the app with its window hidden: in the tray,
or in the Dock on macOS.

| Platform         | What keeps the choice                                                                   | How the launch is known            |
| ---------------- | --------------------------------------------------------------------------------------- | ---------------------------------- |
| Windows          | The system's login items (`setLoginItemSettings`), with `--background`                  | `--background` on the command line |
| macOS            | The system's login items                                                                | `wasOpenedAtLogin`                 |
| Linux (deb)      | `~/.config/autostart/aspen.desktop` (or under `XDG_CONFIG_HOME`), naming the executable | `--background`                     |
| Linux (AppImage) | The same entry, naming the AppImage (`APPIMAGE`), since the mount it runs from changes  | `--background`                     |

The choice Settings shows is read back from that store, so it is what the system holds. It is
offered only by an installed app: a development build would register the bare Electron, as with
`aspen://` links. The Flatpak does not offer it, since a sandboxed app's autostart is the Background
portal's to keep, which the app does not yet ask.

The Linux entry is written by `autostartEntry.ts` here and by `desktop/src/autostart.rs` in the GPUI
app, and `spec/autostart_entry_vectors.json` holds the two to the same text.

## What is kept

`background.json` in the profile holds `hideOnClose` and `told`. Both are this install's alone; the
open-at-login choice is the system's.
