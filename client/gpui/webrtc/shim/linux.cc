// The shim's Linux parts (`platform.h`): cameras through WebRTC's capture module (V4L2), shared
// screens through the desktop portal's picker, and WebRTC's own codecs alone.

#include "platform.h"

#include <glib.h>

#include <cstring>

#include "modules/desktop_capture/desktop_capture_options.h"
#include "modules/desktop_capture/linux/wayland/base_capturer_pipewire.h"
#include "modules/desktop_capture/linux/wayland/shared_screencast_stream.h"
#include "modules/portal/portal_request_response.h"
#include "modules/video_capture/video_capture.h"
#include "modules/video_capture/video_capture_defines.h"
#include "modules/video_capture/video_capture_factory.h"
#include "shim.h"

namespace aspen_platform {
namespace {

// A camera through WebRTC's capture module, which captures on a thread of its own until
// stopped; the module's `StopCapture` joins it.
class ModuleCamera : public Camera {
 public:
  ModuleCamera(webrtc::scoped_refptr<webrtc::VideoCaptureModule> module,
               webrtc::VideoSinkInterface<webrtc::VideoFrame>* sink)
      : module_(std::move(module)) {
    module_->RegisterCaptureDataCallback(sink);
  }
  ~ModuleCamera() override {
    module_->StopCapture();
    module_->DeRegisterCaptureDataCallback();
  }
  bool Start(const webrtc::VideoCaptureCapability& capability) {
    return module_->StartCapture(capability) == 0;
  }

 private:
  webrtc::scoped_refptr<webrtc::VideoCaptureModule> module_;
};

// WebRTC's PipeWire capturer, remembering how the portal answered, so a picker the user closed is
// told apart from a failure.
class PortalCapturer : public webrtc::BaseCapturerPipeWire {
 public:
  explicit PortalCapturer(const webrtc::DesktopCaptureOptions& options)
      : BaseCapturerPipeWire(options, webrtc::CaptureType::kAnyScreenContent) {}
  void OnScreenCastRequestResult(webrtc::xdg_portal::RequestResponse result,
                                 uint32_t stream_node_id,
                                 int fd) override {
    response = result;
    BaseCapturerPipeWire::OnScreenCastRequestResult(result, stream_node_id, fd);
  }
  webrtc::xdg_portal::RequestResponse response = webrtc::xdg_portal::RequestResponse::kUnknown;
};

// The thread's default GLib main context, made for as long as this lives: the portal answers
// through D-Bus calls whose replies are dispatched on it.
class ThreadContext {
 public:
  ThreadContext() : context_(g_main_context_new()) { g_main_context_push_thread_default(context_); }
  ~ThreadContext() {
    g_main_context_pop_thread_default(context_);
    g_main_context_unref(context_);
  }
  ThreadContext(const ThreadContext&) = delete;
  ThreadContext& operator=(const ThreadContext&) = delete;
  GMainContext* get() const { return context_; }

 private:
  GMainContext* const context_;
};

webrtc::DesktopCaptureOptions PortalOptions() {
  webrtc::DesktopCaptureOptions options;
  options.set_allow_pipewire(true);
  options.set_screencast_stream(webrtc::SharedScreenCastStream::CreateDefault());
  return options;
}

// A screen, or a window, the user picks in the desktop's own picker (xdg-desktop-portal's
// ScreenCast, its frames over PipeWire).
class PortalScreen : public Screen {
 public:
  explicit PortalScreen(int fps) : capturer_(PortalOptions()) { capturer_.SetMaxFrameRate(fps); }
  void Start(webrtc::DesktopCapturer::Callback* callback) override { capturer_.Start(callback); }
  void CaptureFrame() override {
    while (g_main_context_iteration(context_.get(), 0)) {
    }
    capturer_.CaptureFrame();
  }
  bool Declined() const override {
    return capturer_.response == webrtc::xdg_portal::RequestResponse::kUserCancelled;
  }

 private:
  // Declared first, so it is made before the capturer, whose portal requests it dispatches, and
  // let go after it.
  ThreadContext context_;
  PortalCapturer capturer_;
};

}  // namespace

bool ListCameras(void* out) {
  std::unique_ptr<webrtc::VideoCaptureModule::DeviceInfo> info(
      webrtc::VideoCaptureFactory::CreateDeviceInfo());
  if (info == nullptr) {
    return false;
  }
  const uint32_t count = info->NumberOfDevices();
  for (uint32_t i = 0; i < count; ++i) {
    char name[webrtc::kVideoCaptureDeviceNameLength] = {};
    char id[webrtc::kVideoCaptureUniqueNameLength] = {};
    if (info->GetDeviceName(i, name, sizeof(name), id, sizeof(id)) != 0) {
      continue;
    }
    awr_device(out, static_cast<int32_t>(i), name, strnlen(name, sizeof(name)), id,
               strnlen(id, sizeof(id)));
  }
  return true;
}

std::unique_ptr<Camera> OpenCamera(const std::string& device,
                                   webrtc::VideoSinkInterface<webrtc::VideoFrame>* sink,
                                   std::string* error) {
  std::unique_ptr<webrtc::VideoCaptureModule::DeviceInfo> info(
      webrtc::VideoCaptureFactory::CreateDeviceInfo());
  if (info == nullptr) {
    *error = "cameras cannot be listed";
    return nullptr;
  }
  auto module = webrtc::VideoCaptureFactory::Create(device.c_str());
  if (module == nullptr) {
    *error = "the camera could not be opened";
    return nullptr;
  }
  webrtc::VideoCaptureCapability wanted;
  wanted.width = AWR_CAMERA_WIDTH;
  wanted.height = AWR_CAMERA_HEIGHT;
  wanted.maxFPS = AWR_CAMERA_FPS;
  wanted.videoType = webrtc::VideoType::kI420;
  webrtc::VideoCaptureCapability capability;
  if (info->GetBestMatchedCapability(device.c_str(), wanted, capability) < 0) {
    capability = wanted;
  }
  auto camera = std::make_unique<ModuleCamera>(std::move(module), sink);
  if (!camera->Start(capability)) {
    *error = "the camera would not start";
    return nullptr;
  }
  return camera;
}

// Whether the portal offers ScreenCast is asked from Rust (`calls::live`), over D-Bus, before a
// share starts.
bool ScreenPickerAvailable() {
  return true;
}

std::unique_ptr<Screen> OpenScreen(int fps) {
  return std::make_unique<PortalScreen>(fps);
}

// Only the portal's picker reaches a screen: under Wayland nothing else may, and the portal
// serves X11 desktops too.
bool OwnPickerAvailable() {
  return false;
}

bool ListSources(void* /*out*/) {
  return false;
}

std::unique_ptr<Screen> OpenSource(bool /*window*/, int64_t /*source*/, int /*fps*/) {
  return nullptr;
}

std::unique_ptr<webrtc::VideoEncoderFactory> VideoEncoders(
    std::unique_ptr<webrtc::VideoEncoderFactory> library) {
  return library;
}

std::unique_ptr<webrtc::VideoDecoderFactory> VideoDecoders(
    std::unique_ptr<webrtc::VideoDecoderFactory> library) {
  return library;
}

}  // namespace aspen_platform
