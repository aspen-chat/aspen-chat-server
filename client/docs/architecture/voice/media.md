# Media

Code: `VoiceCall` in `packages/protocol/src/voice.ts`. Browser media (`getUserMedia`, the call's
`RTCPeerConnection`, a hidden `<audio>` element per received sound) is in `browserMedia.ts`, behind
the `VoiceMedia` interface (`voiceMedia.ts`). It is loaded lazily (`lazyBrowserMedia` in
`platform.ts`) so the protocol package stays importable in Node, and tests pass a fake.

## The call's connection

- A call holds one peer connection (`VoiceMedia.createConnection`), which carries everything the
  user sends and receives: every media section on one transport (`bundlePolicy: "max-bundle"`,
  `rtcpMuxPolicy: "require"`). It is made before `identify`, so the offer that follows `ready` has a
  connection to answer: the call handles each frame as it arrives, and would otherwise meet that
  offer while the connection was still being made. The call engine the phones and the GPUI client
  run makes its own on `ready` instead, its one task reading the offer only once `ready` is handled
  ([Signalling and media](../../../../docs/architecture/voice/signalling.md#joining)).
- The voice server makes every offer, and the call only answers. An `offer` frame carries the
  connection (`call`), a `revision`, the SDP, and `sections`, what each media section carries by its
  mid: one of this client's sources (`sending`), an audio slot (`audioSlot`), another participant's
  video (`video`), or a share's sound (`shareAudio`).
- Offers are answered one at a time, in the order they came (`#negotiation`); the server waits for
  each answer before its next offer.
- A revision already answered, which the server restates after a [resume](joining.md#resuming), is
  answered again with the answer kept for it (`#answered`), never applied a second time. A
  `sections` frame, which a resume brings where no offer is outstanding, only says again what each
  section carries. The server sends one too when a video section's `unplayable` changes (its video
  arrives in a codec this connection did not accept, which the server then does not send); the web
  client reads nothing of `unplayable`, since a browser accepts every codec the server offers. The
  GPUI client shows it in the video's tile (see [The GPUI client](../gpui-client.md)).
- The server offers Opus, VP8, and H.264 (constrained baseline) on the call connection. Its offers
  set each section's own format parameters: a share's sound is stereo at 128 kbps without DTX. The
  answer the client applies says `stereo=1` on the share's sound's payload type where no other
  section has it (`stereoAnswer`), since a browser decodes a section by its own answer.
- An offer the browser cannot apply fails a join in progress as this device's (`CallSetupError`, see
  [joining](joining.md#joining)); in a call, the call is rejoined, since nothing more can be
  negotiated on that connection.

## Sending

- Each source is asked for with `send {source}`. The server's next offer adds a `sending` section
  for it, which the call sets `sendonly` with the source's track before it creates the answer. Once
  the answer is applied, a video's encoding is bounded (`#encode`, `setParameters`): the camera to 4
  Mbps at 30 fps (`CAMERA_ENCODING`), a screen to 25 Mbps at 60 fps (`SCREEN_ENCODING`). These are
  ceilings; the browser's bandwidth estimate decides what is spent.
- A `sending` frame says the server receives the source's media and sends it on. Until it comes the
  source is pending (`#pending`).
- `stopSending` ends a source: its sender's track is taken off at once, and the server takes the
  section away in its next offer.
- Moving to another microphone or camera replaces the sender's track (`replaceTrack`), with no new
  offer.
- A refused `send` (a non-fatal `error` with `refused: "send"`) names the source it refused
  (`source`), and that source alone stops, whether it still waited or was sent on already (the voice
  server refuses each source of a capture connection that failed). A voice server that predates
  `source` names none, and then whatever is still pending stops, since which was refused cannot be
  told. `refusedSources` decides which, held to the call engine's by
  `spec/send_refusal_vectors.json`. The camera stops with `cameraError: "unsent"`; the share stops
  whole, with `shareError: "unsent"`, when its picture is refused, or its sound sent from outside
  the browser, which shares the picture's capture connection; a browser share's sound alone stops
  and the share goes on without it; the microphone stops, with `error` set.

## The microphone

- `getMicrophone` opens the chosen microphone with echo cancellation, noise suppression, and
  automatic gain on, falling back to the default when the chosen one is gone.
- What it captures is sent through a Web Audio gain node, so it goes out at the input volume
  (`INPUT_VOLUME`, 0 to 200%) after the browser's own processing. The call is handed the gain node's
  track, and stopping that track stops the capture too. Without Web Audio the capture is sent as it
  is.
- A stopped microphone's capture is released only once the app's sounds that are not looped have
  ended, starting with any asked for in the same task as the stop, such as the leave sound
  (`soundsEnded` in `soundActivity.ts`, which `playSound` counts sounds for), and at most
  `MICROPHONE_HOLD_LIMIT_MS` (five seconds) after the stop. Nothing is sent or read from it
  meanwhile, though the system shows the microphone in use.
- `VoiceCall.setInputVolume` changes the gain of the open microphone at once, and every microphone
  opens at it. `AspenSync` applies the preference as it changes.
- The microphone is asked for once `ready` arrives, when the user may speak (Speak). It has no
  encoding of its own to bound.

## Receiving

- **Audio slots.** The connection carries one audio slot section for each other microphone in the
  call, up to `ready`'s `audioSlots` (16). It never loses a slot during the call, and has at least
  one. The voice server fills them with whoever is loudest, a muted microphone last, and says whom
  each carries in a `slots` frame (`#slots`), sent before anything of a new speaker arrives on it. A
  slot that changes speaker keeps its section and its track, and usually changes with that frame
  alone; only one moving into or out of a watched camera's stream comes with an offer, and nothing
  of the speaker arrives on it before the client has answered.
- **Each section is in the stream it plays in sync with.** A person's camera and, while it is
  watched, their audio slot are in one stream, a screen and its sound in another, any other slot in
  a stream of its own, as each offer's SDP says (`a=msid`), and the browser synchronizes the audio
  and video of each. A section an offer stops is kept by the server and may come back in a later
  offer carrying someone or something else, in another stream; the call reads what every section
  carries from each offer afresh, and a sound section carrying the same person keeps playing with
  only its gain set again.
- **A share's sound** comes in a `shareAudio` section of its own while its screen is watched
  (below), never to the sharer themself.
- Each audio slot and share's sound plays by its mid through `VoiceMedia.play` once its section is
  answered, and stops (`VoiceMedia.stop`) when an offer takes the section away. How loud each is
  follows whom it carries (see [participants and volume](participants-and-volume.md)).
- **Video only while something shows it.** `showVideo()` returns a function that undoes it; while
  any call of it stands (the call stage, while mounted; see [the call screen](call-screen.md)), the
  call sends `watch` listing every screen and camera others send, as `ready` and `sources` say, up
  to `ready`'s `maxWatchedVideo`, and the preview of its own share sent from outside the browser.
  With none standing it watches nothing, and no video is received. A `watch` the same as the last is
  not sent again.
- The server adds a `video` section for each video watched and sends it once it has a keyframe. A
  screen is a `RemoteScreen` in `state.screens`, a camera in `state.cameras`, each in the order it
  arrived, its `id` the section's mid. Each keeps its place while its section stays.
- `sources` lists a source only once its media has reached the server, so a camera or screen is
  watched only once there is something to show.

## Screen sharing

`startScreenShare()` asks `VoiceMedia.getScreen()`: `getDisplayMedia` with audio, at the screen's
own resolution up to 4K and 60 frames a second (`SCREEN_QUALITY`). `Call.hasScreenCapture` says
whether the call can capture a screen at all (`VoiceMedia.hasScreenCapture`,
`screenCaptureAvailable`: a browser with `getDisplayMedia`, so not a mobile browser; the mobile
apps' native calls answer `true`, since the phone captures its own), and `ShareControl` is offered
only where it is.

| Source                    | Settings                                                                                                                                             |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| `screen` (the picture)    | One layer, up to 25 Mbps at 60 fps (`SCREEN_ENCODING`), starting at the browser's own rate and rising as the connection's bandwidth estimate allows. |
| `screenAudio` (any sound) | Stereo Opus at 128 kbps without DTX, as the offer's section says.                                                                                    |

- Its `contentHint` option marks a picture that moves, such as a game, so the encoder gives up
  resolution rather than frames when bandwidth runs short.
- `stopScreenShare()` stops sending both. The share also ends when the browser's own stop control
  ends the track.
- A share that could not start is `state.shareError` (`ShareFailure`: `denied`, the user declining
  the picker, which the UI shows nothing of; `unsupported`; `failed`; or `unsent`, the voice server
  refusing the share) and a `ScreenShareError` thrown, read from the browser's error by
  `shareFailureOf`, until a share starts, `clearShareError()`, or the call ends; `ShareProblem`
  shows it under the call bar and in the channel's header, as the camera's failures are shown.
- `state.sharingScreen` and `state.localScreen` (the preview track) describe the user's own share. A
  share sent from outside the browser is previewed from the voice server: `localScreen` is then the
  track of a `video` section of the user's own screen, watched while video is shown.
- In Electron, `getDisplayMedia` only works because the main process answers it in
  `setDisplayMediaRequestHandler` (`packages/desktop/src/main/index.ts`), with a picker. See
  [the screen picker](../screen-sharing-and-game-capture/screen-picker.md).
- Game capture and external audio go through `startExternalScreenShare` and
  `startScreenShare({ audio })`. See
  [screen sharing and game capture](../screen-sharing-and-game-capture/index.md).

## Cameras

- `startCamera()` asks `VoiceMedia.getCamera()` for the camera chosen in Settings (`video.input`, a
  device preference), up to 1080p at 30 frames a second (`CAMERA_QUALITY`).
- It is sent as `camera`, up to 4 Mbps at 30 fps (`CAMERA_ENCODING`).
- The user sees it as `state.localCamera`. It moves to another camera when the choice changes and
  stays on: the camera in use is let go before the next opens, since a phone opens one camera at a
  time (iOS ends the first one's track when a second opens). Only the latest of overlapping moves
  takes effect, and where no camera opens the camera turns off with `cameraError` set.
- `stopCamera()` ends it.
- `state.canCamera` says whether the join offer allowed one (Use camera).
- The Android app declares `CAMERA` (and the camera as optional hardware) so its WebView may ask for
  one.

### Camera failures

`getCamera` tries the chosen camera and then every other, so one held by another app does not leave
the user without the rest. A failure is a `CameraError` whose `failure` says why:

| `failure` | Meaning                           |
| --------- | --------------------------------- |
| `none`    | No camera is connected.           |
| `denied`  | Access was denied.                |
| `failed`  | Every camera failed.              |
| `unsent`  | The voice server did not take it. |

It is kept as `state.cameraError` until the camera turns on, `clearCameraError()`, or the call ends.
The call bar shows it under its buttons with what to do.

### Showing cameras

Every picture the call screen draws, a camera or a shared screen, is a `VideoSource` (`voice.ts`): a
`MediaStreamTrack` where the browser carries the call's media, which a `<video>` plays, or in the
mobile apps a surface the phone's call engine draws natively behind the page, named by the engine's
track id, for which the page leaves a hole ([native calls](native-calls.md), Video).
`RemoteScreen.video`, `state.localCamera`, and `state.localScreen` carry one, and every reader
decides by its `kind`.

The call screen shows each camera above its owner's name in place of the avatar. The tile is four
columns wide where they fit and the whole row where not, and the camera's picture in it takes the
camera's own shape (`ScreenTile`'s `natural`, read from the picture as its frames arrive: a track's
from its `<video>`, a native surface's from what the phone reports of it), no taller than 70% of the
screen, so tiles are as uneven as the cameras; on a phone, and wherever the picture is native, the
camera fills its tile instead, cropped ([the call screen](call-screen.md), On a phone). The user's
own is mirrored while it faces them or its direction is unknown (`trackFacing`: a native camera's
facing as the phone says it; a track's `facingMode`, else its name), and a phone's back camera is
not. A camera goes full screen by its corner button or a double click (`ScreenTile`), but not the F
key, which means the shared screen. Each track plays in a `<video>` of its own, since WebKit on iOS
draws a phone's other camera, put on the element that played the first, at the first one's rotated
size, a portrait picture shrunk inside a black square.

## Signalling frames

The signalling frames are the generated `src/generated/voiceSignal.ts`, from
`voice_signal_schema.json`. `pnpm codegen` builds that schema by running the voice server with
`--gen-signal-schema`.
