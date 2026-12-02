# Screen sharing and game capture

Game capture is the desktop shell's own way to share, through a native helper that uses libobs. It
reaches games that display capture cannot. On every platform the desktop shell's ordinary screen
share goes through a picker.

## Pages

- [The capture helper](helper.md): what the helper is, its requests, how the shell runs it, how the
  renderer shares through it, and its WebRTC connection to the voice server.
- [Building the helper](building-the-helper.md): build requirements per platform, the bundled libobs
  on Windows and macOS, and the `libobs` feature on Linux.
- [Game capture on Windows and macOS](game-capture.md): Windows's game hook and its fallback to
  window capture, macOS's application capture, the sound, the encoders, and following the server's
  feedback.
- [Application audio on Linux](application-audio.md): the browser's picture with the helper's sound,
  through PipeWire.
- [The game capture dialog](game-capture-dialog.md): `GameCaptureDialog` per platform, the test
  pattern, and running the shell headlessly.
- [The screen picker](screen-picker.md): how the desktop shell picks a screen or window.
- [Design notes](design-notes.md): why capture is built this way.

## Key files

| Part                               | Where                                                         |
| ---------------------------------- | ------------------------------------------------------------- |
| Helper (Rust, own Cargo workspace) | `packages/desktop/native/capture`                             |
| Helper's request protocol          | top of the helper's `main.rs`                                 |
| The capture connection (str0m)     | `native/capture/src/rtp.rs`                                   |
| libobs bindings (Windows, macOS)   | `native/capture/src/obs/`                                     |
| macOS applications and displays    | `native/capture/src/obs/mac.rs`                               |
| Linux sound                        | `native/capture/src/pipewire_audio.rs`, `app_audio.rs`        |
| Fetching libobs                    | `scripts/fetch-libobs.mjs` (`pnpm fetch:libobs`)              |
| Checking the packaged libobs       | `scripts/check-libobs.mjs`, `check-libobs-signed.mjs`         |
| Main process side                  | `packages/desktop/src/main/gameCapture.ts`, `captureKinds.ts` |
| Renderer side                      | `src/features/voice/gameCapture.ts`                           |
| Answering the capture's offers     | `ExternalSender` in `packages/protocol/src/voiceMedia.ts`     |
| Dialogs                            | `GameCaptureDialog`, `ShareControl`, `SourcePickerDialog`     |
