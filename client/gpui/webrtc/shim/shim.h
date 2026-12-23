// The C interface `aspen_client_webrtc` reaches Google's WebRTC through. WebRTC is C++ compiled
// against Chromium's libc++ (`std::__Cr`), which the Rust side cannot name, so nothing of C++
// crosses: objects are opaque pointers, strings are pointer and length, and what WebRTC tells
// asynchronously reaches Rust through the `awr_*` functions Rust exports (declared at the foot),
// each given back the context pointer Rust handed in. Every function here may be called from any
// thread; those that touch a peer connection go through WebRTC's own proxies, which run the call
// on its signalling thread and wait for it.

#ifndef ASPEN_WEBRTC_SHIM_H_
#define ASPEN_WEBRTC_SHIM_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct AwrFactory AwrFactory;
typedef struct AwrPc AwrPc;
typedef struct AwrDc AwrDc;
typedef struct AwrTrack AwrTrack;
typedef struct AwrSink AwrSink;

typedef struct {
  const char* ptr;
  size_t len;
} AwrStr;

typedef struct {
  const AwrStr* urls;
  size_t url_count;
  AwrStr username;
  AwrStr credential;
} AwrIceServer;

// One encoding of a sender. A field the caller leaves unset is negative (or, for `rid`, empty).
typedef struct {
  AwrStr rid;
  // -1 unset, else 0 or 1.
  int32_t active;
  int64_t max_bitrate;
  double max_framerate;
  double scale_resolution_down_by;
  // -1 unset, else 0 very low, 1 low, 2 medium, 3 high.
  int32_t network_priority;
  // The bitrate priority, WebRTC's `bitrate_priority`; negative unset.
  double bitrate_priority;
} AwrEncoding;

// Where the audio of a factory's connections comes from and goes.
enum {
  // The system's microphone and speakers, through WebRTC's own audio device module.
  AWR_AUDIO_SYSTEM = 0,
  // A tone as the microphone, and what would be played measured rather than played: for checks.
  AWR_AUDIO_TONE = 1,
  // A tone's, with the microphone also hearing what would be played, as one in the same room
  // as the speakers would: for checks of echo cancellation.
  AWR_AUDIO_ROOM = 2,
};

// How the factory's speakers wake and sleep for its sounds (`awr_factory_play`), in
// milliseconds: the output a device that took nothing for a while must take before a sound
// starts (`wake_ms`), how long playout kept for the sounds alone runs on in silence after the
// last (`keep_awake_ms`), how long a sound may wait for its output to start before it is dropped
// (`start_limit_ms`), and how long past its length a sound that has not ended counts as ended
// (`end_grace_ms`).
typedef struct {
  int64_t wake_ms;
  int64_t keep_awake_ms;
  int64_t start_limit_ms;
  int64_t end_grace_ms;
} AwrSpeaker;

// Which video codecs a factory's connections offer.
enum {
  // The library's own (VP8, VP9, and AV1), and H.264 beside them where the platform has it.
  AWR_VIDEO_ALL = 0,
  // H.264 alone, so a peer must send it and be sent it: for checks.
  AWR_VIDEO_H264_ALONE = 1,
};

// `played` and `cues_played` are told what a tone factory's call and its cues would have played.
// `h264` is handed back to the `awr_h264_*` functions Rust exports, which Linux's H.264 goes
// through; `video` is an `AWR_VIDEO_*`.
AwrFactory* awr_factory_create(int32_t audio,
                               double tone_hz,
                               void* played,
                               void* cues_played,
                               AwrSpeaker speaker,
                               void* h264,
                               int32_t video);
void awr_factory_destroy(AwrFactory* factory);

// A new audio track of the factory's microphone, with echo cancellation, noise suppression, and
// automatic gain on.
AwrTrack* awr_factory_microphone(AwrFactory* factory, AwrStr id);

// How loud the microphone is sent: a gain over what it captures, applied after echo cancellation,
// noise suppression, and gain control, so they work on the sound as captured. 1 as captured.
void awr_factory_set_input_volume(AwrFactory* factory, double gain);

// The factory's audio devices: each written as `awr_device(out, index, name, id)`. `recording`
// chooses the microphones, otherwise the speakers. Answers false where the module cannot list.
int32_t awr_factory_devices(AwrFactory* factory, int32_t recording, void* out);
// Moves the factory's microphone or speakers to the device of that index (-1: the system's
// default), restarting it if it was running. Answers false when the module refused.
int32_t awr_factory_use_device(AwrFactory* factory, int32_t recording, int32_t index);
// Whether the factory's microphone device is open: only while a call sends a microphone's
// track, never for a track made and not sent.
int32_t awr_factory_recording(AwrFactory* factory);

// Plays a sound of the call, `count` samples of mono 16-bit sound at 48 kHz, once, or over and
// over until stopped when `looped`, mixed into what the factory's call plays, so the echo
// canceller takes it out of what the microphone sends. The call's playout is kept running while
// a sound plays and for the speaker's `keep_awake_ms` after, and started for one, waking the
// device first (`AwrSpeaker`), so a sound given as the call ends is heard whole. At most two of
// one `sound` play at once. Answers the sound's id for `awr_factory_stop_playing`, or 0
// when it is not played. A tone factory measures the sounds apart from what its call plays.
uint64_t awr_factory_play(AwrFactory* factory,
                          int32_t sound,
                          const int16_t* samples,
                          size_t count,
                          int32_t looped);
// Stops the sound of `id`, if it still plays.
void awr_factory_stop_playing(AwrFactory* factory, uint64_t id);

// A media player's sound, pulled with `context` (`awr_stream_pull`) as the device asks while it
// is active, and mixed into what the factory plays as its cues are, waiting as they do for a
// waking device. Answers the stream's id; it starts inactive.
uint64_t awr_factory_add_stream(AwrFactory* factory, void* context);
// Starts or stops pulling the stream; starting keeps the factory's playout running as a cue
// does. Answers false where the playout could not start.
int32_t awr_factory_stream_active(AwrFactory* factory, uint64_t stream, int32_t active);
// Removes the stream; once this answers, its context is pulled no more.
void awr_factory_remove_stream(AwrFactory* factory, uint64_t stream);
// How long the device holds what it takes before it is heard, in milliseconds, or -1 where it
// does not say.
int32_t awr_factory_playout_delay_ms(AwrFactory* factory);

// A video decoder of the library's own, outside any call: libvpx's VP8 and VP9, and dav1d's AV1,
// as a media player's picture needs. Null where the codec is none of these or does not start.
typedef struct AwrDecoder AwrDecoder;
enum { AWR_CODEC_VP8 = 0, AWR_CODEC_VP9 = 1, AWR_CODEC_AV1 = 2 };
AwrDecoder* awr_decoder_create(int32_t codec);
// Decodes one packet, `key` when it is a key frame, handing each picture it gives to
// `awr_decoded` with `context` before answering, stamped `pts` (or the stamp of the packet it
// was decoded from). Answers false where the packet did not decode.
int32_t awr_decoder_decode(AwrDecoder* decoder,
                           const uint8_t* data,
                           size_t len,
                           int64_t pts,
                           int32_t key,
                           void* context);
void awr_decoder_destroy(AwrDecoder* decoder);

// A peer connection: unified plan, `max-bundle`, RTCP multiplexed. `events` is handed to every
// `awr_pc_*` callback. On failure answers null and writes why to `error` (`awr_string_set`).
AwrPc* awr_pc_create(AwrFactory* factory,
                     const AwrIceServer* servers,
                     size_t server_count,
                     int32_t relay_only,
                     void* events,
                     void* error);
// Closes the connection, after which no callback names its `events`, and frees it.
void awr_pc_destroy(AwrPc* pc);

// Each of these answers through `awr_complete(completion, ok, text)`, once: the SDP for the
// first two, the statistics report as JSON for `awr_pc_stats`, the error's text on failure.
void awr_pc_create_offer(AwrPc* pc, int32_t ice_restart, void* completion);
void awr_pc_create_answer(AwrPc* pc, void* completion);
// `kind`: 0 offer, 1 answer, 2 rollback, 3 provisional answer.
void awr_pc_set_local_description(AwrPc* pc, int32_t kind, AwrStr sdp, void* completion);
void awr_pc_set_remote_description(AwrPc* pc, int32_t kind, AwrStr sdp, void* completion);
void awr_pc_add_ice_candidate(AwrPc* pc,
                              AwrStr mid,
                              int32_t mline_index,
                              AwrStr candidate,
                              void* completion);
// `of`: 0 the connection, 1 a transceiver's sender, 2 its receiver.
void awr_pc_stats(AwrPc* pc, int32_t of, uint32_t transceiver, void* completion);

// Answers the kind of the local description (as above) and writes its SDP, or -1 when none.
int32_t awr_pc_local_description(AwrPc* pc, void* sdp);
// 0 stable, 1 have-local-offer, 2 have-local-pranswer, 3 have-remote-offer,
// 4 have-remote-pranswer, 5 closed.
int32_t awr_pc_signaling_state(AwrPc* pc);
// 0 new, 1 connecting, 2 connected, 3 disconnected, 4 failed, 5 closed.
int32_t awr_pc_connection_state(AwrPc* pc);

// `kind`: 0 audio, 1 video. `direction`: 0 sendrecv, 1 sendonly, 2 recvonly, 3 inactive.
// `track` may be null. Answers the transceiver's number, or -1 with `error` written.
int64_t awr_pc_add_transceiver(AwrPc* pc,
                               int32_t kind,
                               AwrTrack* track,
                               int32_t direction,
                               AwrStr stream_id,
                               const AwrEncoding* encodings,
                               size_t encoding_count,
                               void* error);
// Writes the transceiver's mid; answers false when it has none.
int32_t awr_pc_transceiver_mid(AwrPc* pc, uint32_t transceiver, void* mid);
// The number of the transceiver with this mid, or -1.
int64_t awr_pc_transceiver_by_mid(AwrPc* pc, AwrStr mid);
// Each of these answers true, or false with `error` written.
int32_t awr_pc_set_direction(AwrPc* pc, uint32_t transceiver, int32_t direction, void* error);
int32_t awr_pc_stop_transceiver(AwrPc* pc, uint32_t transceiver, void* error);
int32_t awr_pc_remove_track(AwrPc* pc, uint32_t transceiver, void* error);
int32_t awr_pc_replace_track(AwrPc* pc, uint32_t transceiver, AwrTrack* track, void* error);
// Reads the sender's parameters, keeping them for `awr_pc_set_sender_parameters`, and writes each
// encoding as `awr_encoding(out, encoding)`.
int32_t awr_pc_sender_parameters(AwrPc* pc, uint32_t transceiver, void* out, void* error);
int32_t awr_pc_set_sender_parameters(AwrPc* pc,
                                     uint32_t transceiver,
                                     const AwrEncoding* encodings,
                                     size_t encoding_count,
                                     void* error);
// The track the transceiver's receiver plays, or null.
AwrTrack* awr_pc_receiver_track(AwrPc* pc, uint32_t transceiver);
int32_t awr_pc_set_receiver_volume(AwrPc* pc, uint32_t transceiver, double volume, void* error);
int32_t awr_pc_set_configuration(AwrPc* pc,
                                 const AwrIceServer* servers,
                                 size_t server_count,
                                 int32_t relay_only,
                                 void* error);
// An ordered, reliable data channel, read by `events` from the start; null with `error` written.
AwrDc* awr_pc_create_data_channel(AwrPc* pc, AwrStr label, void* events, void* error);

// A data channel the other side opened starts with no reader; this sets one, which then hears
// what arrived before it too.
void awr_dc_observe(AwrDc* dc, void* events);
int32_t awr_dc_send(AwrDc* dc, int32_t binary, const uint8_t* data, size_t len);
uint64_t awr_dc_buffered_amount(AwrDc* dc);
void awr_dc_set_low_threshold(AwrDc* dc, uint64_t bytes);
// 0 connecting, 1 open, 2 closing, 3 closed.
int32_t awr_dc_state(AwrDc* dc);
void awr_dc_close(AwrDc* dc);
void awr_dc_destroy(AwrDc* dc);

void awr_track_id(AwrTrack* track, void* id);
void awr_track_destroy(AwrTrack* track);

// What a camera is asked for; it gives the nearest it has.
enum {
  AWR_CAMERA_WIDTH = 1920,
  AWR_CAMERA_HEIGHT = 1080,
  AWR_CAMERA_FPS = 30,
};

// The cameras the system lists (WebRTC's capture module, over V4L2, on Linux; AVFoundation on
// macOS): each written as `awr_device(out, index, name, id)`. Answers false where it cannot list
// them. Listing opens none of them.
int32_t awr_cameras(void* out);
// A new video track of the camera whose id `awr_cameras` wrote, capturing until the last track
// of it is gone. Null with `error` written when it would not open or start.
AwrTrack* awr_factory_camera(AwrFactory* factory, AwrStr id, AwrStr device, void* error);
// A new video track of generated frames, a moving bar on a ramp at the camera's size and rate:
// for checks, where there is no camera.
AwrTrack* awr_factory_pattern(AwrFactory* factory, AwrStr id);

// The most frames a second a shared screen is captured at.
enum { AWR_SCREEN_FPS = 60 };
// The box a shared screen is sent within, scaled down with its aspect kept where it is larger: 4K,
// as the TypeScript client's `SCREEN_QUALITY` (`packages/protocol/src/browserMedia.ts`) bounds a
// browser's capture.
enum { AWR_SCREEN_MAX_WIDTH = 3840, AWR_SCREEN_MAX_HEIGHT = 2160 };

// What becomes of a share, told to its `events` by `awr_share_state`.
enum {
  // Its first frame arrived: the user picked what to share.
  AWR_SHARE_STARTED = 1,
  // The user closed the picker without picking.
  AWR_SHARE_DECLINED = 2,
  // It failed, or ended from outside the app: the system's own stop control, or the portal gone.
  AWR_SHARE_ENDED = 3,
};

// Whether this system has the picker `awr_factory_screen` opens: on Linux the desktop portal's,
// which Rust asks of the portal itself (true here); on macOS ScreenCaptureKit's.
int32_t awr_screen_picker_available(void);

// The size a shared screen's frame captured at `width` by `height` pixels is sent at, written to
// `sent_width` and `sent_height`, through the conversion every captured frame takes: for checks of
// the bound.
void awr_screen_sent_size(int32_t width,
                          int32_t height,
                          int32_t* sent_width,
                          int32_t* sent_height);

// What a shared screen's picture comes from, `awr_factory_screen`'s `choice`.
enum {
  // What the user picks in the system's own picker, which opens now.
  AWR_SCREEN_SYSTEM = 0,
  // The pattern, started at once: for checks.
  AWR_SCREEN_PATTERN = 1,
  // The screen `awr_list_sources` wrote as `source`.
  AWR_SCREEN_DISPLAY = 2,
  // The window `awr_list_sources` wrote as `source`.
  AWR_SCREEN_WINDOW = 3,
};

// The box a listed source's thumbnail is scaled to fit within, its aspect kept.
enum { AWR_THUMBNAIL_WIDTH = 320, AWR_THUMBNAIL_HEIGHT = 180 };
// The side of a listed window's application icon, in pixels.
enum { AWR_ICON_SIZE = 32 };

// Whether this system lists screens and windows for a picker of the app's own (`awr_list_sources`):
// on macOS, through WebRTC's capturers that need no ScreenCaptureKit; on Linux none, where only
// the portal's picker reaches a screen.
int32_t awr_own_picker_available(void);

// Every screen, then every window, that a picker of the app's own may share, each written as
// `awr_source(out, kind, source, name, thumbnail, icon)`: `kind` `AWR_SCREEN_DISPLAY` or
// `AWR_SCREEN_WINDOW`, a picture of each taken now (which macOS asks the user's permission for),
// and a window's application icon where it has one. Answers false where it cannot list them.
int32_t awr_list_sources(void* out);

// A picture handed to Rust: `width` by `height` pixels of BGRA with straight alpha, rows
// `width * 4` bytes apart, valid for the call.
typedef struct {
  const uint8_t* pixels;
  int32_t width;
  int32_t height;
} AwrPicture;

// A new video track of a shared screen: as `choice` says, the system's picker's pick, the
// pattern, or the screen or window `source` names (`awr_list_sources`). `events` hears what
// becomes of it, then `awr_share_done` once nothing will name it again, which is when the last
// track of it is gone. Where `motion` is set the track is hinted as motion (`kFluid`), so its
// encoder keeps the frame rate and gives up resolution; otherwise it is a screencast, which keeps
// the resolution.
AwrTrack* awr_factory_screen(AwrFactory* factory,
                             AwrStr id,
                             int32_t choice,
                             int64_t source,
                             int32_t motion,
                             void* events);

// Hands each frame of a video track to `awr_frame(context, ...)`, upright, as BGRA, mirrored
// left to right when `mirror` is set, scaled down to fit within `max_width` by `max_height` where
// it is larger (0: no bound), on whichever thread WebRTC delivers it. Null when the track is not
// video.
AwrSink* awr_track_watch(AwrTrack* track,
                         int32_t mirror,
                         int32_t max_width,
                         int32_t max_height,
                         void* context);
// Stops a watch: once it answers, `awr_frame` is not called with its context again.
void awr_sink_destroy(AwrSink* sink);

#ifdef __cplusplus
}  // extern "C"
#endif

// What Rust exports for the shim to call.
#ifdef __cplusplus
extern "C" {
#endif
void awr_string_set(void* out, const char* data, size_t len);
void awr_complete(void* completion, int32_t ok, const char* data, size_t len);
void awr_device(void* out, int32_t index, const char* name, size_t name_len, const char* id,
                size_t id_len);
// `icon` is null where the source has none.
void awr_source(void* out,
                int32_t kind,
                int64_t source,
                const char* name,
                size_t name_len,
                const AwrPicture* thumbnail,
                const AwrPicture* icon);
void awr_encoding(void* out, const AwrEncoding* encoding);
void awr_pc_state(void* events, int32_t state);
void awr_pc_candidate(void* events,
                      const char* mid,
                      size_t mid_len,
                      int32_t mline_index,
                      const char* candidate,
                      size_t candidate_len,
                      const char* ufrag,
                      size_t ufrag_len);
void awr_pc_data_channel(void* events, AwrDc* channel);
void awr_dc_state_changed(void* events, int32_t state);
void awr_dc_message(void* events, int32_t binary, const uint8_t* data, size_t len);
void awr_dc_low(void* events);
// One of WebRTC's log lines, of its severity (2 warning, 3 error).
void awr_log(int32_t severity, const char* message, size_t len);
// What a tone factory would have played, as its root mean square from 0 to 1 over each of its
// windows: a hundredth of a second for the call's voices, a tenth for the cues.
void awr_played(void* played, double rms);
// A decoded picture (`awr_decoder_decode`): 4:2:0, the planes `width` by `height` and half that,
// rounded up, with their strides in bytes. `matrix` is H.273's matrix coefficients (1 BT.709, 6
// BT.601, 9 BT.2020) or -1 where the stream does not say; `full_range` whether the samples take
// all of their bits rather than the studio range.
void awr_decoded(void* context,
                 int64_t pts,
                 int32_t width,
                 int32_t height,
                 const uint8_t* y,
                 int32_t y_stride,
                 const uint8_t* u,
                 int32_t u_stride,
                 const uint8_t* v,
                 int32_t v_stride,
                 int32_t matrix,
                 int32_t full_range);
// Fills `samples`, `frames` of `channels` interleaved at `rate`, from -1 to 1, with a media
// stream's next sound (`awr_factory_add_stream`), on the device's thread.
void awr_stream_pull(void* context, float* samples, size_t frames, size_t channels, int32_t rate);
// What became of a share (`AWR_SHARE_*`), from its capture thread.
void awr_share_state(void* events, int32_t state);
// A share's source is gone: `events` is named no more.
void awr_share_done(void* events);
// One picture's planes, 4:2:0: `width` by `height`, and half that rounded up, with their strides
// in bytes.
typedef struct {
  int32_t width;
  int32_t height;
  const uint8_t* y;
  int32_t y_stride;
  const uint8_t* u;
  int32_t u_stride;
  const uint8_t* v;
  int32_t v_stride;
} AwrPlanes;
// An encoded access unit, Annex B, and whether it is an IDR picture.
typedef struct {
  const uint8_t* data;
  size_t len;
  int32_t keyframe;
} AwrEncoded;
// H.264 on Linux, through the OpenH264 the factory's `h264` names. Whether a library is there
// now, which the factories' formats follow, so what is offered can be decoded and encoded.
int32_t awr_h264_available(void* h264);
// A decoder, or null where the library will not make one; used from one thread at a time.
void* awr_h264_decoder_open(void* h264);
// Decodes one access unit (Annex B): 1 with its picture in `out`, read until the decoder's next
// call; 0 where it gave none; -1 where it was refused.
int32_t awr_h264_decode(void* decoder, const uint8_t* data, size_t len, AwrPlanes* out);
void awr_h264_decoder_close(void* decoder);
// An encoder of a stream that spends up to `max_bps` and `start_bps` from the start, at up to
// `max_fps`, a shared screen where `screen` is set; or null where the library will not make one.
void* awr_h264_encoder_open(void* h264,
                            uint32_t max_bps,
                            uint32_t start_bps,
                            double max_fps,
                            int32_t screen);
// Encodes `frame`, an IDR picture where `keyframe` is set: 1 with it in `out`, read until the
// encoder's next call; 0 where the rate control skipped it; -1 where it was refused.
int32_t awr_h264_encode(void* encoder, const AwrPlanes* frame, int32_t keyframe, AwrEncoded* out);
void awr_h264_encoder_rates(void* encoder, uint32_t bps, double fps);
void awr_h264_encoder_close(void* encoder);
// A frame of a watched track: `len` bytes of BGRA, `width * 4` to a row, top row first.
// `timestamp_us` is when it is to be shown (a received frame) or was captured (one sent), on
// WebRTC's monotonic clock.
void awr_frame(void* context,
               const uint8_t* bgra,
               size_t len,
               int32_t width,
               int32_t height,
               int64_t timestamp_us);
#ifdef __cplusplus
}  // extern "C"
#endif

#endif  // ASPEN_WEBRTC_SHIM_H_
