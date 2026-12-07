# Screen sharing and game capture: design notes

Rationale behind the [screen sharing and game capture](index.md) pages.

## The helper

See [the capture helper](helper.md).

- **Game capture goes through libobs.** Its `game_capture` hooks Direct3D and OpenGL on Windows,
  which reaches games that display capture cannot. On macOS its window capture streams games that a
  browser's share of the system picker's choice could not.
- **The helper is a separate executable, not a Node addon.** x264's aligned allocations trip
  Chromium's allocator in every Electron process, and native capture code must not be able to take
  the app down.
- **The helper sends straight to the voice server, over a WebRTC connection of its own.** The video
  never passes through the shell or the browser, so it is encoded once. The connection is negotiated
  like any client's, the voice server offering and the helper answering through the renderer, so the
  server has one way of negotiating to build and test.
- **The helper is a str0m peer in frame mode.** str0m packetizes H.264 and Opus, answers NACKs, and
  writes sender reports, which the helper would otherwise write itself; its `rust-crypto` feature
  keeps DTLS and SRTP free of C on every platform the helper builds for.
- **Frames are stamped with their capture time, not the instant they are sent.** The picture and the
  sound are encoded on threads of their own, at delays of their own, and a viewer synchronizes the
  two by the sender reports' times, so stamping each frame as it is sent would put the difference
  between the encoders' delays between picture and sound. str0m's reports give no RTP time for a
  stream whose last frame is stamped in the future, so the clock is paired with the quickest frame
  seen rather than the first.
- **Its bandwidth estimate steers the encoder.** The voice server estimates no bandwidth for what it
  receives, so the sender's own estimate, from the server's transport-wide feedback, is what brings
  a game's bitrate down on a narrow uplink, as a browser's does for a browser share.
- **The helper speaks UDP alone.** This is a known weakness, not a design goal: it reaches the
  server from one socket on the interface its route takes, and has no TCP, so a network that blocks
  UDP to the voice server leaves game capture without a way through, though the call itself goes on
  over the voice server's TCP candidates.
- **The shell starts only capture kinds the helper's last listing offered.** The renderer cannot
  have libobs open a source of any other kind.
- **Keyframe requests are answered by a one-second keyframe interval.** libobs cannot be asked for a
  keyframe; the helper counts the requests and logs how many came.

## The bundled libobs

See [building the helper](building-the-helper.md).

- **Windows ships the OBS Project's release files exactly as signed.** Anti-cheat systems whitelist
  the injected game hook by that signature.
- **macOS ships them as signed too, under the OBS Project's signature rather than Aspen's.** The
  files are the ones OBS Studio runs, byte for byte, which `check-libobs-signed.mjs` can prove of a
  package, and Aspen's release takes on nothing of their signing. The cost is that the helper needs
  `disable-library-validation`, which it would need for any library not signed by Aspen's team.
- **macOS takes the release's own files rather than building libobs.** OBS's macOS build needs its
  own dependency builds and Xcode project; the release is what the OBS Project tests, and the same
  version as Windows's.

## Windows capture

See [game capture](game-capture.md).

- **A game capture lies over a window capture of the same window, shown whenever the hook delivers
  nothing.** The game may not have presented yet, an anti-cheat may have refused the hook (after
  which the source never tries again), the window may not be a game, or a hook that ran may stop: a
  stale hook left in a process can answer each new injection with a stop signal, round after round.
  No wait can tell those cases from a hook still on its way, so neither waits: the window is in the
  picture from the first frame, and the hook's picture covers it the moment it comes. The window
  capture is hidden while the hook delivers, so it is not drawn.
- **HDR is tone-mapped by BT.2408 maxRGB, from the display's peak to its SDR white.** The stream is
  SDR (H.264 constrained baseline), so an HDR picture must be brought down; libobs's own mapping is
  Reinhard's curve, which puts SDR white at half brightness and flattens the picture. maxRGB leaves
  everything up to near SDR white as it is and rolls off only the highlights above, so an HDR game
  looks as it would in SDR. The display's peak is what the game's picture reaches on that display,
  so it is the input's ceiling; OBS's filter does the mapping, rather than a shader of the helper's
  own, so it stays in step with libobs's colour handling.
- **The GPU's encoder is tried before x264.** The game and x264 want the same cores, and a GPU
  encoder takes the picture as a texture. Every encoder is set to the same H.264 constrained
  baseline, no B-frames, constant bitrate, and one-second keyframes, so the voice server and every
  viewer see one stream whichever encodes it.
- **NVIDIA, then Intel, then AMD, then x264.** Each GPU module registers its encoder only when its
  test program finds that vendor's GPU, so with one GPU the order decides nothing; with two, the
  first vendor present wins, and each module copes with a picture rendered on the other adapter by
  reading it back. x264 is always there.
- **The encoder is chosen as the output starts, not when its module loads.** A module that found the
  GPU registers its encoder, but libobs makes the encoder itself as the output starts, and that is
  where a driver turns one down; the helper then tries the next.
- **The encoders' test programs sit beside the helper, not under `libobs/`.** libobs runs them from
  beside the executable that loaded it.

## macOS capture

See [game capture](game-capture.md#macos-a-windows-picture-and-sound).

- **A game is captured as a window, not an application.** `screen_capture`'s application mode shows
  the whole display with only the application's windows drawn on it, a frame the size of the monitor
  around the game, and draws nothing of League of Legends, whose window it leaves black in OBS
  Studio as well. Window mode shows the window alone, wherever it is, and lists the game's window
  apart from its launcher's and client's, which call themselves by the same name. Its cost is that a
  window the game recreates, going in or out of full screen, is not followed.
- **One pick gives the picture and its sound.** ScreenCaptureKit carries an application's sound in
  the same stream as its picture, so there is nothing to choose separately, and no list of every
  application playing sound for the sharer to scroll through.
- **The display is the one showing most of the application's largest window.** OBS's application
  capture shows one display; the largest window is the game's rather than a launcher's or a
  toolbar's.

## Linux

See [application audio](application-audio.md).

- **On Linux the picture is the browser's own share.** The desktop portal's picker can be raised
  only by the process owning the requesting window, which the helper is not.
- **On Linux the application's ports are linked to the helper's stream.** The game keeps playing to
  its own output while the call hears it.

## The Linux dialog

See [the game capture dialog](game-capture-dialog.md#a-known-weakness).

- **Sound and picture are chosen separately on Linux.** This is a known weakness, not a design goal:
  one choice of "this game" is the better experience. The portal tells the app nothing about the
  application behind the window the user picked.
