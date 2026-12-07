# The desktop app's log file

Every desktop install, on Windows, macOS, and Linux (the Flatpak included), keeps a log on disk, so
a problem can be read back after it happened from a packaged app that has no console. It never
leaves the machine.

## Where it is

In Electron's logs directory for the app (`app.getPath("logs")`), as `aspen.log` and
`aspen.old.log`:

| Platform | Directory                                             |
| -------- | ----------------------------------------------------- |
| Windows  | `%APPDATA%\Aspen\logs\`                               |
| macOS    | `~/Library/Logs/Aspen/`                               |
| Linux    | `~/.config/Aspen/logs/`                               |
| Flatpak  | `~/.var/app/com.aspen_chat.client/config/Aspen/logs/` |

The app is called `Aspen` by `extraMetadata` in `electron-builder.yml`; a development run is called
by the workspace package's name instead. A drive that gives the shell a profile of its own
(`ASPEN_DESKTOP_USER_DATA`) gets its log there too, under `logs/`. Removing the app's data on
Windows' uninstall removes `%APPDATA%\Aspen`, the log with it.

## What it holds

One entry per line, stamped in UTC to the millisecond, with who wrote it and how serious it is
(`2026-12-06T14:03:27.418Z capture info: …`); a message's later lines are indented beneath it.

- `main`: everything the main process writes to its console, the libraries it runs included,
  `console.log` as `info` (`startFileLog` in `packages/desktop/src/main/fileLog.ts`), beginning with
  a line naming the app's version, the platform and its release, the architecture, and Electron's
  version; and the end of any child process, the page's among them (`child-process-gone`,
  `render-process-gone`).
- `capture`: every line the capture helper writes, its own and libobs's (`logCaptureLine`), which
  includes how each capture is made
  ([the capture helper](screen-sharing-and-game-capture/helper.md)).
- `page`: the page's console warnings and errors, with where they were written, but not its
  information or debug messages (`PAGE_LEVELS` in `index.ts`).

What the page and the helper write can name servers, addresses, windows, and applications.

## How it rolls

`aspen.log` takes entries until the next would carry it past 256 KiB (`LOG_FILE_BYTES` in
`rollingLog.ts`), when it becomes `aspen.old.log`, replacing the one before, and a new `aspen.log`
begins. The two never hold more than 512 KiB together, and once the log has rolled they hold at
least its last 256 KiB, less one entry. One entry takes at most 8 KiB (`ENTRY_BYTES`), cut on a
character's first byte and marked `[…]`, so no one message empties the log. A running capture writes
two report lines every five seconds, roughly half a MiB an hour, so during a capture the two files
hold about its last hour.

Entries are written synchronously, so what was logged before a crash is on disk. A write that fails
is told once on stderr and ends the file log for that run; the console goes on as before.
