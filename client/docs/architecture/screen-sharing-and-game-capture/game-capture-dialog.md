# The game capture dialog

`GameCaptureDialog` is opened from `ShareControl`, the share button the call bar and the voice
channel header both use. It follows the platform.

In the desktop app the button waits, disabled and labelled "Screen share loading…", until the helper
has said what it can capture, and then offers its menu (your screen, or a game). Only a shell whose
helper cannot say offers the screen alone.

## Windows and macOS

It lists the windows the capture sources can be pointed at, each once, with a checkbox for their
sound, on by default. A window two kinds can capture is offered by the first the helper lists, its
best: on Windows a game is offered by game capture, whose hook falls back on a window capture of it
([game capture](game-capture.md#windows-the-game-hook)), and only the windows game capture does not
list come from window capture. Windows are matched by their target's value, which both kinds share.
On macOS the list is of applications, and the checkbox takes the sound from the picture's own source
([game capture](game-capture.md#macos-an-applications-picture-and-sound)).

## Linux

It lists the applications playing sound as a "Game audio" picker.

- It preselects the only one when just one plays, until the user picks.
- It lists them again twice a second while it is open, so an application that starts or stops
  playing appears or goes.
- A pick stands while its application is listed, and falls to no audio when it goes.
- Its button opens the system's picker for the picture.

### A known weakness

Choosing the sound and the picture separately is a known weakness, not a design goal. One choice of
"this game" is the better experience. It is out of reach only because the portal tells the app
nothing about the application behind the window the user picked.

Look for ways to close that gap:

- A video track's label names the window on X11, which could identify its application.
- A future portal may report the window's application.

## The test pattern

A development shell started with `ASPEN_TEST_MEDIA` naming a clip also offers it as a test pattern,
looped through libobs's media source with its sound. Without it no test pattern is offered. On Linux
the helper offers no pictures, so there is no test pattern there either.

A shell without the helper on disk shows no game option.

## Running the shell headlessly

The drives run the shell headlessly with:

| Variable                               | Effect                                                                                      |
| -------------------------------------- | ------------------------------------------------------------------------------------------- |
| `ASPEN_DESKTOP_HIDDEN=1`               | Runs the shell hidden.                                                                      |
| `ASPEN_DESKTOP_FAKE_MEDIA=1`           | Chromium answers `getDisplayMedia` itself with a synthetic screen, so no picker is shown.   |
| `ASPEN_DESKTOP_USER_DATA`              | Points at a scratch profile.                                                                |
| `ASPEN_DESKTOP_UNENCRYPTED_SESSIONS=1` | In an unpackaged shell, keeps sign-ins without a keyring, which a drive's machine may lack. |
