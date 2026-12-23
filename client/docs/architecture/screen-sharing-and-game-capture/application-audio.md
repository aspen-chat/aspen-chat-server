# Application audio on Linux

On Linux the picture is the browser's own screen share, and the helper captures only one
application's sound. On Windows and macOS the helper captures a game's picture and its sound
together (see [game capture](game-capture.md)).

Linux has no game hook. Its window and screen capture goes through the desktop portal, whose picker
only the process owning the requesting window can raise. The helper is not that process.

So on Linux, X11 and Wayland alike, a game is shared as a browser screen share whose sound comes
from the helper instead of the browser:

1. The picture is picked in the system's picker, and marked `contentHint: "motion"`.
2. `VoiceCall.startScreenShare({ audio })` takes an `ExternalAudio`.
3. Any sound the browser captured is dropped.
4. It sends the picture from the browser, and asks the voice server to receive `screenAudio` from
   outside it (`send` with `external: true`).
5. The voice server offers the capture connection for it, and the `ExternalAudio` hands the first
   offer to the helper's `startAudio` request, which answers it and captures the application's sound
   alone. Later offers go to `answer` (see [the helper](helper.md#its-requests)). `startScreenShare`
   resolves once the first offer is answered.

## The PipeWire capture

`native/capture/src/pipewire_audio.rs`, which the catalogue names `aspen_pipewire_app_audio`:

- opens a capture stream and links one application's output ports to it;
- follows that application by process id while it runs, and across a restart by its name and binary
  together (`application.name` and `application.process.binary`). Names repeat between programs
  (`SDL Application`, `Chromium`), so the name alone finds it only when a single process carries
  that name and nothing says that process runs another binary; otherwise the capture is silent until
  the application plays again.

The game keeps playing to its own output while the call hears it.

`app_audio.rs` cuts what arrives into 20 ms frames, encodes them as Opus with libopus (128 kbps
unless asked otherwise), and sends them on the capture connection (see
[the helper's connection](helper.md#its-connection)). Its bitrate does not follow the bandwidth
estimate. Each frame is stamped with when its first sample entered PipeWire's graph, not when it was
encoded: PipeWire times each cycle on `CLOCK_MONOTONIC` and says how long ago the buffer's first
sample was captured (`pw_stream_get_time_n`'s `now` less its `delay`), and `first_sample_at` in
`pipewire_audio.rs` carries that onto the `Instant` the stamps are on, which is `CLOCK_MONOTONIC` on
Linux too. A frame begun in an earlier buffer is reckoned back from the next buffer's time by the
samples it carried over. Stamped at encoding instead, the sound would be claimed a buffer or more
later than it was played, and a viewer would hold it that much behind the picture.

## What the helper offers on Linux

- No video kinds. Its catalogue says `pictures: false`, so the shell offers no test pattern either.
- The applications playing sound, as `applicationAudio`.
