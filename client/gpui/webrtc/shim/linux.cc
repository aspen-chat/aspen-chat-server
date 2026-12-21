// The shim's Linux parts (`platform.h`): cameras through WebRTC's capture module (V4L2), shared
// screens through the desktop portal's picker, and H.264 beside WebRTC's own codecs, through the
// OpenH264 the app loads (`aspen_client_media::openh264`), which Rust drives (`awr_h264_*`).

#include "platform.h"

#include <glib.h>

#include <cstring>
#include <optional>
#include <vector>

#include "api/video/i420_buffer.h"
#include "api/video_codecs/h264_profile_level_id.h"
#include "api/video_codecs/video_decoder.h"
#include "api/video_codecs/video_encoder.h"
#include "beside.h"
#include "common_video/h264/h264_bitstream_parser.h"
#include "media/base/media_constants.h"
#include "modules/video_coding/codecs/h264/include/h264.h"
#include "modules/video_coding/include/video_codec_interface.h"
#include "modules/video_coding/include/video_error_codes.h"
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

// Whether the desktop portal left the session bus after it was there. WebRTC waits for the
// portal's answer to an open picker for as long as it takes, and a portal that crashed gives none.
class PortalWatch {
 public:
  // Told through the thread's default main context.
  PortalWatch()
      : id_(g_bus_watch_name(G_BUS_TYPE_SESSION,
                             "org.freedesktop.portal.Desktop",
                             G_BUS_NAME_WATCHER_FLAGS_NONE,
                             Appeared,
                             Vanished,
                             this,
                             /*user_data_free_func=*/nullptr)) {}
  ~PortalWatch() { g_bus_unwatch_name(id_); }
  PortalWatch(const PortalWatch&) = delete;
  PortalWatch& operator=(const PortalWatch&) = delete;
  bool gone() const { return gone_; }

 private:
  static void Appeared(GDBusConnection*, const char*, const char*, gpointer watch) {
    static_cast<PortalWatch*>(watch)->seen_ = true;
  }
  // Also told once at the start where the portal is not running yet, which the share's first
  // request starts.
  static void Vanished(GDBusConnection*, const char*, gpointer watch) {
    auto* const self = static_cast<PortalWatch*>(watch);
    self->gone_ = self->gone_ || self->seen_;
  }

  bool seen_ = false;
  bool gone_ = false;
  const guint id_;
};

// A screen, or a window, the user picks in the desktop's own picker (xdg-desktop-portal's
// ScreenCast, its frames over PipeWire).
class PortalScreen : public Screen, public webrtc::DesktopCapturer::Callback {
 public:
  explicit PortalScreen(int fps) : capturer_(PortalOptions()) { capturer_.SetMaxFrameRate(fps); }
  void Start(webrtc::DesktopCapturer::Callback* callback) override {
    callback_ = callback;
    capturer_.Start(this);
  }
  void CaptureFrame() override {
    while (g_main_context_iteration(context_.get(), 0)) {
    }
    // A share under way takes its frames from PipeWire, and needs the portal no more.
    if (!flowing_ && watch_.gone()) {
      RTC_LOG(LS_ERROR) << "The desktop portal went away before the share it was asked for began.";
      callback_->OnCaptureResult(webrtc::DesktopCapturer::Result::ERROR_PERMANENT, nullptr);
      return;
    }
    capturer_.CaptureFrame();
  }
  void OnCaptureResult(webrtc::DesktopCapturer::Result result,
                       std::unique_ptr<webrtc::DesktopFrame> frame) override {
    flowing_ = flowing_ || result == webrtc::DesktopCapturer::Result::SUCCESS;
    callback_->OnCaptureResult(result, std::move(frame));
  }
  bool Declined() const override {
    return capturer_.response == webrtc::xdg_portal::RequestResponse::kUserCancelled;
  }

 private:
  // Declared first, so it is made before what it dispatches for, and let go after them.
  ThreadContext context_;
  PortalWatch watch_;
  webrtc::DesktopCapturer::Callback* callback_ = nullptr;
  bool flowing_ = false;
  PortalCapturer capturer_;
};

// The level H.264 is offered at: 5.2, OpenH264's highest, whose largest picture is 4096 by 2304
// (ITU-T H.264, table A-1), so a peer sending a 4K screen or a 1080p game at 60 frames a second
// is within what was offered.
constexpr webrtc::H264Level kH264Level = webrtc::H264Level::kLevel5_2;

// What OpenH264 is offered for, encoding and decoding alike: the baseline profiles, which it
// encodes (as baseline, with nothing constrained baseline lacks) and decodes with no picture held
// back, at `kH264Level`, in packetization mode 1, the one the voice server offers. None while no
// library is there, so nothing is offered that cannot be made.
std::vector<webrtc::SdpVideoFormat> H264Formats(void* h264) {
  if (awr_h264_available(h264) == 0) {
    return {};
  }
  return {
      webrtc::CreateH264Format(webrtc::H264Profile::kProfileConstrainedBaseline, kH264Level, "1"),
      webrtc::CreateH264Format(webrtc::H264Profile::kProfileBaseline, kH264Level, "1"),
  };
}

// OpenH264's decoder, through Rust.
class OpenH264Decoder : public webrtc::VideoDecoder {
 public:
  explicit OpenH264Decoder(void* h264) : h264_(h264) {}
  ~OpenH264Decoder() override { Release(); }

  bool Configure(const Settings& /*settings*/) override {
    Release();
    decoder_ = awr_h264_decoder_open(h264_);
    return decoder_ != nullptr;
  }

  int32_t Decode(const webrtc::EncodedImage& image, int64_t /*render_time_ms*/) override {
    if (decoder_ == nullptr || callback_ == nullptr) {
      return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }
    if (image.data() == nullptr || image.size() == 0) {
      return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }
    AwrPlanes out{};
    const int32_t decoded = awr_h264_decode(decoder_, image.data(), image.size(), &out);
    if (decoded < 0) {
      // WebRTC asks the sender for a keyframe.
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    if (decoded == 0) {
      return WEBRTC_VIDEO_CODEC_OK;
    }
    webrtc::scoped_refptr<webrtc::I420Buffer> buffer =
        webrtc::I420Buffer::Copy(out.width, out.height, out.y, out.y_stride, out.u, out.u_stride,
                                 out.v, out.v_stride);
    webrtc::VideoFrame frame = webrtc::VideoFrame::Builder()
                                   .set_video_frame_buffer(buffer)
                                   .set_rtp_timestamp(image.RtpTimestamp())
                                   .set_color_space(image.ColorSpace())
                                   .build();
    callback_->Decoded(frame, std::nullopt, std::nullopt);
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback* callback) override {
    callback_ = callback;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t Release() override {
    if (decoder_ != nullptr) {
      awr_h264_decoder_close(decoder_);
      decoder_ = nullptr;
    }
    return WEBRTC_VIDEO_CODEC_OK;
  }

  DecoderInfo GetDecoderInfo() const override {
    DecoderInfo info;
    info.implementation_name = "OpenH264";
    info.is_hardware_accelerated = false;
    return info;
  }

 private:
  void* const h264_;
  void* decoder_ = nullptr;
  webrtc::DecodedImageCallback* callback_ = nullptr;
};

// The QPs WebRTC's own OpenH264 encoder asks its frames be scaled down above and up below
// (`kLowH264QpThreshold`, `kHighH264QpThreshold` in `h264_encoder_impl.cc`).
constexpr int kLowQp = 24;
constexpr int kHighQp = 37;

// OpenH264's encoder, through Rust: one stream, no simulcast, in packetization mode 1, which lets
// a picture's one slice be split across packets.
class OpenH264Encoder : public webrtc::VideoEncoder {
 public:
  explicit OpenH264Encoder(void* h264) : h264_(h264) {}
  ~OpenH264Encoder() override { Release(); }

  int InitEncode(const webrtc::VideoCodec* codec, const Settings& /*settings*/) override {
    if (codec == nullptr || codec->codecType != webrtc::kVideoCodecH264 || codec->width == 0 ||
        codec->height == 0 || codec->maxFramerate == 0) {
      return WEBRTC_VIDEO_CODEC_ERR_PARAMETER;
    }
    if (codec->numberOfSimulcastStreams > 1) {
      return WEBRTC_VIDEO_CODEC_ERR_SIMULCAST_PARAMETERS_NOT_SUPPORTED;
    }
    Release();
    width_ = codec->width;
    height_ = codec->height;
    encoder_ = awr_h264_encoder_open(
        h264_, codec->maxBitrate * 1000, codec->startBitrate * 1000, codec->maxFramerate,
        codec->mode == webrtc::VideoCodecMode::kScreensharing ? 1 : 0);
    if (encoder_ == nullptr) {
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    bps_ = codec->startBitrate * 1000;
    keyframe_wanted_ = true;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback* callback) override {
    callback_ = callback;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t Release() override {
    if (encoder_ != nullptr) {
      awr_h264_encoder_close(encoder_);
      encoder_ = nullptr;
    }
    return WEBRTC_VIDEO_CODEC_OK;
  }

  int32_t Encode(const webrtc::VideoFrame& frame,
                 const std::vector<webrtc::VideoFrameType>* frame_types) override {
    if (encoder_ == nullptr || callback_ == nullptr) {
      return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    }
    if (frame_types != nullptr && !frame_types->empty() &&
        (*frame_types)[0] == webrtc::VideoFrameType::kVideoFrameKey) {
      keyframe_wanted_ = true;
    }
    // Paused by the rate allocation: a keyframe asked for waits until it resumes.
    if (bps_ == 0 || (frame_types != nullptr && !frame_types->empty() &&
                      (*frame_types)[0] == webrtc::VideoFrameType::kEmptyFrame)) {
      return WEBRTC_VIDEO_CODEC_OK;
    }
    webrtc::scoped_refptr<webrtc::I420BufferInterface> i420 =
        frame.video_frame_buffer()->ToI420();
    if (i420 == nullptr) {
      return WEBRTC_VIDEO_CODEC_ENCODER_FAILURE;
    }
    const AwrPlanes planes{i420->width(),  i420->height(),  i420->DataY(), i420->StrideY(),
                           i420->DataU(),  i420->StrideU(), i420->DataV(), i420->StrideV()};
    AwrEncoded out{};
    const int32_t encoded = awr_h264_encode(encoder_, &planes, keyframe_wanted_ ? 1 : 0, &out);
    if (encoded < 0) {
      return WEBRTC_VIDEO_CODEC_ERROR;
    }
    if (encoded == 0) {
      callback_->OnFrameDropped(frame.rtp_timestamp(), /*spatial_id=*/0,
                                /*is_end_of_temporal_unit=*/true);
      return WEBRTC_VIDEO_CODEC_OK;
    }
    if (out.keyframe != 0) {
      keyframe_wanted_ = false;
    }
    webrtc::EncodedImage image;
    image.SetEncodedData(webrtc::EncodedImageBuffer::Create(out.data, out.len));
    image._encodedWidth = i420->width();
    image._encodedHeight = i420->height();
    image.SetRtpTimestamp(frame.rtp_timestamp());
    image.SetColorSpace(frame.color_space());
    image.set_frame_type(out.keyframe != 0 ? webrtc::VideoFrameType::kVideoFrameKey
                                           : webrtc::VideoFrameType::kVideoFrameDelta);
    parser_.ParseBitstream(image);
    image.qp_ = parser_.GetLastSliceQp().value_or(-1);
    webrtc::CodecSpecificInfo specific;
    specific.codecType = webrtc::kVideoCodecH264;
    specific.codecSpecific.H264.packetization_mode = webrtc::H264PacketizationMode::NonInterleaved;
    specific.codecSpecific.H264.temporal_idx = webrtc::kNoTemporalIdx;
    specific.codecSpecific.H264.idr_frame = out.keyframe != 0;
    specific.codecSpecific.H264.base_layer_sync = false;
    callback_->OnEncodedImage(image, &specific);
    return WEBRTC_VIDEO_CODEC_OK;
  }

  void SetRates(const RateControlParameters& parameters) override {
    if (encoder_ == nullptr) {
      return;
    }
    bps_ = parameters.bitrate.get_sum_bps();
    if (bps_ > 0) {
      awr_h264_encoder_rates(encoder_, bps_, parameters.framerate_fps);
    }
  }

  EncoderInfo GetEncoderInfo() const override {
    EncoderInfo info;
    info.supports_native_handle = false;
    info.implementation_name = "OpenH264";
    info.scaling_settings = ScalingSettings(kLowQp, kHighQp);
    info.is_hardware_accelerated = false;
    info.supports_simulcast = false;
    info.preferred_pixel_formats = {webrtc::VideoFrameBuffer::Type::kI420};
    if (width_ > 0) {
      info.mapped_resolution = Resolution(width_, height_);
    }
    return info;
  }

 private:
  void* const h264_;
  void* encoder_ = nullptr;
  webrtc::EncodedImageCallback* callback_ = nullptr;
  webrtc::H264BitstreamParser parser_;
  int width_ = 0;
  int height_ = 0;
  uint32_t bps_ = 0;
  bool keyframe_wanted_ = true;
};

// What OpenH264 makes, while a library is there.
class OpenH264Decoders : public webrtc::VideoDecoderFactory {
 public:
  explicit OpenH264Decoders(void* h264) : h264_(h264) {}
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override {
    return H264Formats(h264_);
  }
  std::unique_ptr<webrtc::VideoDecoder> Create(const webrtc::Environment& /*env*/,
                                               const webrtc::SdpVideoFormat& /*format*/) override {
    return std::make_unique<OpenH264Decoder>(h264_);
  }

 private:
  void* const h264_;
};

class OpenH264Encoders : public webrtc::VideoEncoderFactory {
 public:
  explicit OpenH264Encoders(void* h264) : h264_(h264) {}
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override {
    return H264Formats(h264_);
  }
  std::unique_ptr<webrtc::VideoEncoder> Create(const webrtc::Environment& /*env*/,
                                               const webrtc::SdpVideoFormat& /*format*/) override {
    return std::make_unique<OpenH264Encoder>(h264_);
  }

 private:
  void* const h264_;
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
    std::unique_ptr<webrtc::VideoEncoderFactory> library,
    void* h264) {
  return std::make_unique<Beside<webrtc::VideoEncoderFactory, webrtc::VideoEncoder>>(
      std::move(library), std::make_unique<OpenH264Encoders>(h264));
}

std::unique_ptr<webrtc::VideoDecoderFactory> VideoDecoders(
    std::unique_ptr<webrtc::VideoDecoderFactory> library,
    void* h264) {
  return std::make_unique<Beside<webrtc::VideoDecoderFactory, webrtc::VideoDecoder>>(
      std::move(library), std::make_unique<OpenH264Decoders>(h264));
}

}  // namespace aspen_platform
