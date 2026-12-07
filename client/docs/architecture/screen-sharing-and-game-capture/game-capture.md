# Game capture on Windows and macOS

On Windows and macOS the helper captures one source through libobs, encodes it as H.264 constrained
baseline, with the GPU's encoder where OBS has a module for it and x264 otherwise, and sends it
straight to the voice server on the capture connection (see
[the helper's connection](helper.md#its-connection)), whose feedback steers it. On Linux the picture
is the browser's own screen share, and the helper captures only the sound (see
[application audio](application-audio.md)).

## Windows: the game hook

`game_capture` hooks Direct3D and OpenGL, which reaches games that display capture cannot.

- A game capture is made with the fastest hook rate. A hook that ran but captured nothing is tried
  again every 0.4 s.
- Beneath it in the scene lies a window capture of the same window, through Windows.Graphics.Capture
  (`window_capture` with the Windows 10 method, `libobs-winrt`; `hook::window_layer`), so the share
  shows the window from its first frame whatever the hook does. The hook delivers nothing when:
  - the game has not presented yet;
  - an anti-cheat refused the hook (after which the source never tries again);
  - the window is not a game;
  - a hook that ran stopped, or a stale one left in the process answers each injection with a stop
    signal.
- For as long as the share runs, `hook::watch_hook` looks four times a second: while the game
  capture has a size (its hook is delivering frames) the window capture is hidden, and whenever it
  has none the window capture is shown. Each change is logged on stderr, and the five-second report
  says which is shown. The sound is unchanged.

## Windows: the display's brightness and HDR

As a capture of a window starts, the helper reads the display the window is on (`obs/display.rs`):
from Windows's display configuration, whether it shows HDR and the brightness it gives SDR content
("SDR content brightness"); from DXGI, the brightest it shows (what Windows HDR Calibration set, or
the display's own report).

- That brightness becomes libobs's SDR white level (`obs_set_video_levels`). On an HDR display,
  Windows.Graphics.Capture hands libobs a window in scRGB, where SDR white sits at that brightness,
  and libobs divides by its own level to bring the picture back to SDR. Left unset that level is
  zero, and every window capture comes out black.
- On an HDR display, a game capture is told that a 10-bit picture is HDR10 (`rgb10a2_space`
  `2100pq`), which libobs's hook cannot tell from SDR, so libobs tone-maps it rather than drawing PQ
  values as SDR colour, which looks washed out. A game that presents 10-bit SDR on an HDR display
  comes out too dark. Floating-point (scRGB) pictures need no telling.
- On an HDR display, every source is tone-mapped onto the SDR stream by OBS's HDR tone mapping
  filter (`hdr_tonemap_filter`, from `obs-filters`) in its BT.2408 maxRGB mode (`tone_map` in
  `obs/capture.rs`). The display's SDR white becomes the stream's white, and only what lies above it
  is rolled off: a game's picture is mapped from the display's peak, a window's from SDR white to
  itself, which leaves SDR content as drawn. Without it libobs maps HDR to SDR by Reinhard's curve,
  which halves SDR white and flattens the whole picture. The filter passes an SDR picture untouched.
- A display that cannot be read takes OBS Studio's default level, 300 nits, and the colour space is
  left as it is, both logged; a display whose peak DXGI does not report takes 1000 nits.

`obs/desktop_test.rs` checks this on a real desktop: it captures a Notepad window as a share does,
by window capture and by game capture over the window capture beneath it, and Paint's white canvas
with the tone mapping and without, and judges the picture libobs makes for the encoder by its
brightness. It is ignored by default: run it with `cargo test -- --ignored`, with
`ASPEN_TEST_LIBOBS` naming the bundled libobs and its `bin/64bit` on the `PATH`.

## macOS: a window's picture and sound

A game is captured as a window: OBS's `screen_capture` source in its window mode (`type` 1), named
by its `CGWindowID`, which shows that window alone, through ScreenCaptureKit (`obs/mac.rs`). It
follows the window wherever it is, on another display, behind other windows, or fullscreen in a
Space of its own, and at its own size as it resizes, fitted inside the output.

- **The windows offered** are those ScreenCaptureKit lists as an application's own (window layer 0),
  at least 64 points on each side, named by their application and title ("Safari — Start Page"), so
  that the windows of several processes calling themselves the same (a game's launcher, client, and
  game) are told apart. They are ordered by application name, then title, each lowercased, by code
  point, then by id. A window off screen counts when it has a title: a game in full screen has a
  Space of its own, which is off screen while the sharer looks at Aspen to choose it, and so is a
  minimised window; untitled windows off screen are applications' hidden helpers. Aspen and its
  helper are left out.
- **The window is checked as the capture starts**: one no longer listed is refused with a reason
  saying so. The source is set to look among hidden windows too (`show_hidden_windows`), since it
  otherwise finds its window only among those on screen.
- **A window closed and opened again is a new window**, with a new id, so a game that recreates its
  window (switching between full screen and a window) leaves the capture showing nothing until it is
  shared again.
- **Its sound comes from the same source**, the same ScreenCaptureKit stream as the picture, so one
  pick gives both and there is no audio source of its own: the listing names its audio kind empty,
  and the output's audio encoder takes the libobs mix the source plays into. With the dialog's sound
  checkbox off, the output has no audio encoder and none of it is sent.
- **It captures only with the Screen & System Audio Recording permission**, granted to Aspen in
  System Settings, Privacy & Security. The helper's errors say so.
- libobs draws through its OpenGL module (`libobs-opengl`); its Metal one is experimental.

## When the game quits

A capture of a game or a window ends on its own once the program it shows exits, and the page's
share with it (`ended`, then `voice:capture-ended`).

On Windows (`obs/process_watch.rs`):

- The program is found as the capture starts: the visible window whose title, class, and executable
  the capture's `window` setting names (OBS's `title:class:executable`), or, when none has that
  title any longer, whose class and executable it names. Only a match whose windows all belong to
  one process is taken; otherwise the helper logs that the capture will not end on its own.
- Its process is held open and waited on, not its window, which a game may close and open again
  (switching to fullscreen) without quitting.

On macOS (`end_with_process` in `obs/mac.rs`), the process owning the window is watched through a
kqueue, which reports the exit of the process it was registered for and never of a later one given
the same id.

Either way, the capture it ends is the one it was started for: under one lock with the requests the
helper handles (`end_on_its_own` in `main.rs`), a capture started since is left running.

## The sound

With the picture goes the captured program's own sound: on Windows through
`wasapi_process_output_capture` (OBS's "Application Audio Capture", a beta feature), pointed at the
same window as the picture; on macOS from the picture's own source (above).

- It is encoded as Opus by obs-ffmpeg.
- It is sent on the same capture connection, in a `sending` section of its own for the share's
  `screenAudio`.
- The sharer is not sent it back.

## The encoder

Every encoder produces H.264 constrained baseline, which every browser decodes, with no B-frames, at
a constant bitrate, with a keyframe every second. Its bitrate is four fifths of the connection's
bandwidth estimate from the start, up to the one the capture was started with (12 Mbps from the app;
see [the helper's connection](helper.md#its-connection)). Which one encodes is decided as the
capture starts (`VIDEO_ENCODERS` in `obs/capture.rs`): the first of these whose module registered it
and that starts.

| Encoder                                                                             | OBS module         | Registered when                                                                      |
| ----------------------------------------------------------------------------------- | ------------------ | ------------------------------------------------------------------------------------ |
| NVIDIA NVENC (`obs_nvenc_h264_tex`)                                                 | `obs-nvenc`        | `obs-nvenc-test.exe` finds an NVIDIA GPU with an H.264 encoder.                      |
| Intel Quick Sync (`obs_qsv11_v2`)                                                   | `obs-qsv11`        | `obs-qsv-test.exe` finds an Intel GPU.                                               |
| AMD AMF (`h264_texture_amf`)                                                        | `obs-ffmpeg`       | AMD's runtime is installed and `obs-amf-test.exe` finds a GPU with an H.264 encoder. |
| VideoToolbox on Apple silicon (`com.apple.videotoolbox.videoencoder.ave.avc`)       | `mac-videotoolbox` | VideoToolbox lists the media engine's H.264 encoder.                                 |
| VideoToolbox on an Intel Mac's GPU (`com.apple.videotoolbox.videoencoder.h264.gva`) | `mac-videotoolbox` | VideoToolbox lists the GPU's H.264 encoder.                                          |
| x264 (`obs_x264`)                                                                   | `obs-x264`         | Always.                                                                              |

- A GPU encoder leaves the game its cores. It takes the picture as a texture, with no copy through
  memory, when the picture is rendered on that GPU; rendered on another (a laptop's integrated GPU,
  say), the module reads each frame back and encodes it the same.
- On Windows each module runs its test program as it loads, from beside the helper's executable,
  where `fetch-libobs.mjs` and the installer put them (see
  [building the helper](building-the-helper.md#windows)). Without its program a module registers no
  encoder.
- A module registers its encoder on finding the GPU, but libobs makes the encoder itself as the
  output starts, and one a driver turns down there (no H.264, a GPU already encoding all it can) is
  skipped for the next, with the reason on stderr. The `done` reply to `start` names the encoder in
  use, and the helper logs it.
- `ASPEN_CAPTURE_ENCODER` names one encoder id to use alone, for finding out whether a GPU's encoder
  is what is going wrong.
- NVENC runs preset p4 with the low-latency tuning, one pass, and no lookahead; Quick Sync the
  balanced target usage with one frame in flight; AMF the quality preset, which the module lowers to
  what the GPU keeps up with at the size and rate; x264 veryfast, tuned for zero latency.
- VideoToolbox is told not to reorder frames. Its constant bitrate needs Apple silicon; on an Intel
  Mac the module takes an average bitrate instead, which the helper caps at the bitrate over each
  second. VideoToolbox's software encoder is left to x264.
- OBS's VideoToolbox module offers only plain baseline, so its SPS lacks the constrained flags. The
  output sets them on every baseline SPS it sends (`obs/h264.rs`): constrained baseline is baseline
  without flexible macroblock ordering, arbitrary slice order, or redundant slices, which no encoder
  libobs has uses, and it is what the capture connection offers (`42e01f`). VideoToolbox puts the
  parameter sets in every keyframe itself; the output puts the encoder's in front of a keyframe that
  lacks them.
- `obs/mac_test.rs` checks on a Mac, against the fetched OBS files, that VideoToolbox is chosen over
  x264 and sent as constrained baseline, encoding libobs's empty picture, which needs no permission.
  It is ignored by default: run it with `cargo test -- --ignored` after `pnpm fetch:libobs`.

## Following the server's feedback

| Feedback from the server | What the helper does                                                                                                                                                                                                                                                      |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| NACK                     | str0m resends from what it sent.                                                                                                                                                                                                                                          |
| Transport-wide feedback  | str0m's bandwidth estimate follows it, and the encoder's bitrate follows four fifths of the estimate: a sharp fall at once, any other change at most every 1.5 seconds, from 500 kbps to the bitrate started with (NVENC answers each change with a keyframe of its own). |
| Keyframe request         | Counted; the one-second keyframe interval answers it, since libobs cannot be asked for one.                                                                                                                                                                               |
