// What the shim does differently on each desktop: its cameras, the screen capturer behind the
// system's picker, and the video codecs beside the library's own (`beside.h`). `shim.cc` is the
// same everywhere and calls these; `linux.cc` and `mac.mm` each define them, and `build.rs`
// compiles the one of the platform it builds for.

#ifndef ASPEN_WEBRTC_PLATFORM_H_
#define ASPEN_WEBRTC_PLATFORM_H_

#include <cstdint>
#include <memory>
#include <string>

#include "api/video/video_frame.h"
#include "api/video/video_sink_interface.h"
#include "api/video_codecs/video_decoder_factory.h"
#include "api/video_codecs/video_encoder_factory.h"
#include "modules/desktop_capture/desktop_capturer.h"

namespace aspen_platform {

// A camera capturing into the sink it was opened with, until it is destroyed, which stops it
// and waits until no frame is being handed over.
class Camera {
 public:
  virtual ~Camera() = default;
};

// Writes each camera the system lists as `awr_device(out, index, name, id)`; false where they
// cannot be listed. Listing opens none of them.
bool ListCameras(void* out);

// Opens the camera of `device`, an id `ListCameras` wrote, asked for `AWR_CAMERA_WIDTH` by
// `AWR_CAMERA_HEIGHT` at `AWR_CAMERA_FPS` and given the nearest it has, handing its frames to
// `sink` from a thread of its own. Null with `error` written where it would not open or start.
std::unique_ptr<Camera> OpenCamera(const std::string& device,
                                   webrtc::VideoSinkInterface<webrtc::VideoFrame>* sink,
                                   std::string* error);

// A capture of a shared screen, what the user picks in the system's own picker (which `Start`
// opens) or a screen or window picked in the app's own: made, used, and destroyed on one thread,
// the share's own.
class Screen {
 public:
  virtual ~Screen() = default;
  // Starts capturing, opening the system's picker first where it is its pick; what it captures is
  // told to `callback` by `CaptureFrame`.
  virtual void Start(webrtc::DesktopCapturer::Callback* callback) = 0;
  // Takes the picker's answers waiting for this thread, then captures the latest frame.
  virtual void CaptureFrame() = 0;
  // Whether the capture ended because the user closed the system's picker without picking,
  // rather than failing or being stopped.
  virtual bool Declined() const = 0;
};

// Whether this system has the picker `OpenScreen` opens.
bool ScreenPickerAvailable();

// A capture of up to `fps` frames a second behind the system's picker, or null where this system
// has none.
std::unique_ptr<Screen> OpenScreen(int fps);

// Whether this system lists screens and windows for the app's own picker (`ListSources`).
bool OwnPickerAvailable();

// Writes each screen, then each window, the app's own picker may share, as `awr_list_sources`
// says; false where they cannot be listed.
bool ListSources(void* out);

// A capture of up to `fps` frames a second of the screen (or, where `window` is set, the window)
// `source` names, as `ListSources` wrote it; null where it cannot be opened.
std::unique_ptr<Screen> OpenSource(bool window, int64_t source, int fps);

// The encoders and decoders calls use: `library`'s (WebRTC's own VP8, VP9, and AV1), with the
// platform's own of other codecs beside them, offered after the library's: H.264, through
// VideoToolbox on macOS and on Linux through the OpenH264 `h264` names (`awr_factory_create`).
std::unique_ptr<webrtc::VideoEncoderFactory> VideoEncoders(
    std::unique_ptr<webrtc::VideoEncoderFactory> library,
    void* h264);
std::unique_ptr<webrtc::VideoDecoderFactory> VideoDecoders(
    std::unique_ptr<webrtc::VideoDecoderFactory> library,
    void* h264);

}  // namespace aspen_platform

#endif  // ASPEN_WEBRTC_PLATFORM_H_
