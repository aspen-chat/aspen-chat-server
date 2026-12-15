// The shim's implementation over WebRTC's native API (`shim.h` says what crosses and how).

#include "shim.h"

#include <glib.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <thread>
#include <string>
#include <utility>
#include <vector>

#include "api/audio/audio_device.h"
#include "api/audio/builtin_audio_processing_builder.h"
#include "api/audio/create_audio_device_module.h"
#include "api/audio_codecs/builtin_audio_decoder_factory.h"
#include "api/audio_codecs/builtin_audio_encoder_factory.h"
#include "api/create_modular_peer_connection_factory.h"
#include "api/enable_media.h"
#include "api/environment/environment.h"
#include "api/environment/environment_factory.h"
#include "api/jsep.h"
#include "api/media_stream_interface.h"
#include "api/peer_connection_interface.h"
#include "api/priority.h"
#include "api/rtc_error.h"
#include "api/rtp_parameters.h"
#include "api/rtp_transceiver_interface.h"
#include "api/scoped_refptr.h"
#include "api/set_local_description_observer_interface.h"
#include "api/set_remote_description_observer_interface.h"
#include "api/stats/rtc_stats_collector_callback.h"
#include "api/stats/rtc_stats_report.h"
#include "api/video/i420_buffer.h"
#include "api/video/video_broadcaster.h"
#include "api/video/video_frame.h"
#include "api/video/video_rotation.h"
#include "api/video/video_sink_interface.h"
#include "api/video_codecs/video_decoder_factory_template.h"
#include "api/video_codecs/video_decoder_factory_template_dav1d_adapter.h"
#include "api/video_codecs/video_decoder_factory_template_libvpx_vp8_adapter.h"
#include "api/video_codecs/video_decoder_factory_template_libvpx_vp9_adapter.h"
#include "api/video_codecs/video_encoder_factory_template.h"
#include "api/video_codecs/video_encoder_factory_template_libaom_av1_adapter.h"
#include "api/video_codecs/video_encoder_factory_template_libvpx_vp8_adapter.h"
#include "api/video_codecs/video_encoder_factory_template_libvpx_vp9_adapter.h"
#include "modules/audio_device/include/test_audio_device.h"
#include "modules/desktop_capture/desktop_capture_options.h"
#include "modules/desktop_capture/desktop_capture_types.h"
#include "modules/desktop_capture/desktop_capturer.h"
#include "modules/desktop_capture/desktop_frame.h"
#include "modules/desktop_capture/linux/wayland/base_capturer_pipewire.h"
#include "modules/desktop_capture/linux/wayland/shared_screencast_stream.h"
#include "modules/portal/portal_request_response.h"
#include "modules/video_capture/video_capture.h"
#include "modules/video_capture/video_capture_defines.h"
#include "modules/video_capture/video_capture_factory.h"
#include "pc/video_track_source.h"
#include "api/task_queue/pending_task_safety_flag.h"
#include "api/units/time_delta.h"
#include "rtc_base/logging.h"
#include "rtc_base/ssl_adapter.h"
#include "rtc_base/thread.h"
#include "rtc_base/time_utils.h"
#include "libyuv/convert.h"
#include "libyuv/convert_argb.h"
#include "libyuv/planar_functions.h"

namespace {

std::string text(AwrStr s) {
  return s.len == 0 ? std::string() : std::string(s.ptr, s.len);
}

void set(void* out, const std::string& value) {
  awr_string_set(out, value.data(), value.size());
}

void fail(void* error, const webrtc::RTCError& e) {
  std::string message = e.message();
  if (message.empty()) {
    message = webrtc::ToString(e.type());
  }
  set(error, message);
}

void complete(void* completion, bool ok, const std::string& value) {
  awr_complete(completion, ok ? 1 : 0, value.data(), value.size());
}

// A tone of `hz` at a quarter of full scale, as a microphone, for checks: what arrives at the
// other side is then known.
class ToneCapturer : public webrtc::TestAudioDeviceModule::Capturer {
 public:
  explicit ToneCapturer(double hz) : hz_(hz) {}
  int SamplingFrequency() const override { return kRate; }
  int NumChannels() const override { return 1; }
  bool Capture(webrtc::BufferT<int16_t>* buffer) override {
    const size_t samples = webrtc::TestAudioDeviceModule::SamplesPerFrame(kRate);
    buffer->SetData(samples, [&](std::span<int16_t> data) {
      for (int16_t& sample : data) {
        sample = static_cast<int16_t>(8192.0 * std::sin(phase_));
        phase_ += 2.0 * M_PI * hz_ / kRate;
        if (phase_ > 2.0 * M_PI) {
          phase_ -= 2.0 * M_PI;
        }
      }
      return samples;
    });
    return true;
  }

 private:
  static constexpr int kRate = 48000;
  const double hz_;
  double phase_ = 0;
};

// Measures what a tone factory would have played, a tenth of a second at a time.
class LevelRenderer : public webrtc::TestAudioDeviceModule::Renderer {
 public:
  explicit LevelRenderer(void* played) : played_(played) {}
  int SamplingFrequency() const override { return kRate; }
  int NumChannels() const override { return 1; }
  bool Render(std::span<const int16_t> data) override {
    for (int16_t sample : data) {
      const double x = sample / 32768.0;
      sum_ += x * x;
    }
    counted_ += data.size();
    if (counted_ >= kRate / 10) {
      if (played_ != nullptr) {
        awr_played(played_, std::sqrt(sum_ / counted_));
      }
      sum_ = 0;
      counted_ = 0;
    }
    return true;
  }

 private:
  static constexpr int kRate = 48000;
  void* const played_;
  double sum_ = 0;
  size_t counted_ = 0;
};

// The cues being played, mixed and resampled to whatever rate their audio device module asks.
class CuePlayer : public webrtc::AudioTransport {
 public:
  void Add(std::vector<int16_t> samples) {
    std::lock_guard<std::mutex> held(mutex_);
    playing_.push_back(Cue{std::move(samples), 0});
  }

  bool Idle() {
    std::lock_guard<std::mutex> held(mutex_);
    return playing_.empty();
  }

  int32_t RecordedDataIsAvailable(const void*,
                                  size_t,
                                  size_t,
                                  size_t,
                                  uint32_t,
                                  uint32_t,
                                  int32_t,
                                  uint32_t,
                                  bool,
                                  uint32_t& new_level) override {
    new_level = 0;
    return 0;
  }

  int32_t NeedMorePlayData(size_t frames,
                           size_t,
                           size_t channels,
                           uint32_t rate,
                           void* out,
                           size_t& written,
                           int64_t* elapsed_time_ms,
                           int64_t* ntp_time_ms) override {
    auto* samples = static_cast<int16_t*>(out);
    const double step = static_cast<double>(kRate) / rate;
    std::lock_guard<std::mutex> held(mutex_);
    for (size_t frame = 0; frame < frames; ++frame) {
      double sum = 0;
      for (Cue& cue : playing_) {
        const size_t at = static_cast<size_t>(cue.position);
        if (at < cue.samples.size()) {
          const double next = at + 1 < cue.samples.size() ? cue.samples[at + 1] : 0;
          sum += cue.samples[at] + (cue.position - at) * (next - cue.samples[at]);
        }
        cue.position += step;
      }
      const auto sample = static_cast<int16_t>(std::clamp(sum, -32768.0, 32767.0));
      for (size_t channel = 0; channel < channels; ++channel) {
        samples[frame * channels + channel] = sample;
      }
    }
    std::erase_if(playing_, [](const Cue& cue) { return cue.position >= cue.samples.size(); });
    written = frames;
    *elapsed_time_ms = -1;
    *ntp_time_ms = -1;
    return 0;
  }

  void PullRenderData(int, int, size_t, size_t, void*, int64_t*, int64_t*) override {}

 private:
  static constexpr int kRate = 48000;
  struct Cue {
    std::vector<int16_t> samples;
    // Where it is, in its own samples.
    double position;
  };
  std::mutex mutex_;
  std::vector<Cue> playing_;
};

webrtc::RtpTransceiverDirection direction_of(int32_t direction) {
  switch (direction) {
    case 0:
      return webrtc::RtpTransceiverDirection::kSendRecv;
    case 1:
      return webrtc::RtpTransceiverDirection::kSendOnly;
    case 2:
      return webrtc::RtpTransceiverDirection::kRecvOnly;
    default:
      return webrtc::RtpTransceiverDirection::kInactive;
  }
}

std::optional<webrtc::SdpType> sdp_type_of(int32_t kind) {
  switch (kind) {
    case 0:
      return webrtc::SdpType::kOffer;
    case 1:
      return webrtc::SdpType::kAnswer;
    case 2:
      return webrtc::SdpType::kRollback;
    case 3:
      return webrtc::SdpType::kPrAnswer;
    default:
      return std::nullopt;
  }
}

int32_t kind_of(webrtc::SdpType type) {
  switch (type) {
    case webrtc::SdpType::kOffer:
      return 0;
    case webrtc::SdpType::kAnswer:
      return 1;
    case webrtc::SdpType::kRollback:
      return 2;
    case webrtc::SdpType::kPrAnswer:
      return 3;
  }
  return -1;
}

int32_t priority_number(webrtc::Priority priority) {
  switch (priority) {
    case webrtc::Priority::kVeryLow:
      return 0;
    case webrtc::Priority::kLow:
      return 1;
    case webrtc::Priority::kMedium:
      return 2;
    case webrtc::Priority::kHigh:
      return 3;
  }
  return 1;
}

webrtc::Priority priority_of(int32_t number) {
  switch (number) {
    case 0:
      return webrtc::Priority::kVeryLow;
    case 2:
      return webrtc::Priority::kMedium;
    case 3:
      return webrtc::Priority::kHigh;
    default:
      return webrtc::Priority::kLow;
  }
}

// Writes what the caller set of `from` into `to`, leaving the rest as it was.
void apply(const AwrEncoding& from, webrtc::RtpEncodingParameters& to) {
  if (from.rid.len > 0) {
    to.rid = text(from.rid);
  }
  if (from.active >= 0) {
    to.active = from.active != 0;
  }
  if (from.max_bitrate >= 0) {
    to.max_bitrate_bps = static_cast<int>(from.max_bitrate);
  }
  if (from.max_framerate >= 0) {
    to.max_framerate = from.max_framerate;
  }
  if (from.scale_resolution_down_by >= 0) {
    to.scale_resolution_down_by = from.scale_resolution_down_by;
  }
  if (from.network_priority >= 0) {
    to.network_priority = priority_of(from.network_priority);
  }
  if (from.bitrate_priority >= 0) {
    to.bitrate_priority = from.bitrate_priority;
  }
}

void tell(void* out, const webrtc::RtpEncodingParameters& encoding) {
  AwrEncoding e;
  e.rid = AwrStr{encoding.rid.data(), encoding.rid.size()};
  e.active = encoding.active ? 1 : 0;
  e.max_bitrate = encoding.max_bitrate_bps ? *encoding.max_bitrate_bps : -1;
  e.max_framerate = encoding.max_framerate ? *encoding.max_framerate : -1;
  e.scale_resolution_down_by =
      encoding.scale_resolution_down_by ? *encoding.scale_resolution_down_by : -1;
  e.network_priority = priority_number(encoding.network_priority);
  e.bitrate_priority = encoding.bitrate_priority;
  awr_encoding(out, &e);
}

webrtc::PeerConnectionInterface::IceServers servers_of(const AwrIceServer* servers,
                                                       size_t count) {
  webrtc::PeerConnectionInterface::IceServers made;
  for (size_t i = 0; i < count; ++i) {
    webrtc::PeerConnectionInterface::IceServer server;
    for (size_t u = 0; u < servers[i].url_count; ++u) {
      server.urls.push_back(text(servers[i].urls[u]));
    }
    server.username = text(servers[i].username);
    server.password = text(servers[i].credential);
    made.push_back(std::move(server));
  }
  return made;
}

class Observer;

// WebRTC's warnings and errors, handed to Rust's `log` (`awr_log`); nothing reaches stderr.
class ToRust : public webrtc::LogSink {
 public:
  void OnLogMessage(const std::string& message) override {
    awr_log(webrtc::LS_WARNING, message.data(), message.size());
  }
  void OnLogMessage(absl::string_view message, webrtc::LoggingSeverity severity) override {
    awr_log(severity, message.data(), message.size());
  }
  void OnLogMessage(const std::string& message, webrtc::LoggingSeverity severity) override {
    awr_log(severity, message.data(), message.size());
  }
};

}  // namespace

struct AwrTrack {
  webrtc::scoped_refptr<webrtc::MediaStreamTrackInterface> track;
};

struct AwrFactory {
  // Whether the audio is a tone's (`AWR_AUDIO_TONE`).
  bool tone = false;
  std::unique_ptr<webrtc::Thread> network;
  std::unique_ptr<webrtc::Thread> signaling;
  webrtc::scoped_refptr<webrtc::AudioDeviceModule> adm;
  // Kept to set the microphone's gain on (`awr_factory_set_input_volume`).
  webrtc::scoped_refptr<webrtc::AudioProcessing> apm;
  // The cues' own audio device module (`awr_factory_play`), which `cues` feeds; null where none
  // started, when cues are not played. Used on the network thread only, as are `cue_playout`
  // and `cue_alive`, which ends the checks that stop its playout once the factory goes.
  std::unique_ptr<CuePlayer> cues;
  webrtc::scoped_refptr<webrtc::AudioDeviceModule> cue_adm;
  bool cue_playout = false;
  webrtc::scoped_refptr<webrtc::PendingTaskSafetyFlag> cue_alive;
  webrtc::scoped_refptr<webrtc::PeerConnectionFactoryInterface> factory;
};

struct AwrDc;

namespace {

class ChannelObserver : public webrtc::DataChannelObserver {
 public:
  ChannelObserver(webrtc::DataChannelInterface* channel, void* events)
      : channel_(channel), events_(events) {}
  void OnStateChange() override {
    awr_dc_state_changed(events_, static_cast<int32_t>(channel_->state()));
  }
  void OnMessage(const webrtc::DataBuffer& buffer) override {
    awr_dc_message(events_, buffer.binary ? 1 : 0, buffer.data.data(), buffer.data.size());
  }
  void OnBufferedAmountChange(uint64_t sent) override {
    const uint64_t now = channel_->buffered_amount();
    const uint64_t before = now + sent;
    const uint64_t threshold = threshold_.load();
    if (before > threshold && now <= threshold) {
      awr_dc_low(events_);
    }
  }
  void set_threshold(uint64_t bytes) { threshold_.store(bytes); }

 private:
  webrtc::DataChannelInterface* const channel_;
  void* const events_;
  std::atomic<uint64_t> threshold_{0};
};

}  // namespace

struct AwrDc {
  webrtc::scoped_refptr<webrtc::DataChannelInterface> channel;
  std::unique_ptr<ChannelObserver> observer;
  uint64_t threshold = 0;
};

namespace {

class Observer : public webrtc::PeerConnectionObserver {
 public:
  explicit Observer(void* events) : events_(events) {}
  void OnSignalingChange(webrtc::PeerConnectionInterface::SignalingState) override {}
  void OnDataChannel(webrtc::scoped_refptr<webrtc::DataChannelInterface> channel) override {
    auto* dc = new AwrDc{std::move(channel), nullptr, 0};
    awr_pc_data_channel(events_, dc);
  }
  void OnIceGatheringChange(webrtc::PeerConnectionInterface::IceGatheringState) override {}
  void OnIceCandidate(const webrtc::IceCandidate* candidate) override {
    const std::string mid = candidate->sdp_mid();
    const std::string sdp = candidate->ToString();
    const std::string ufrag = candidate->candidate().username();
    awr_pc_candidate(events_, mid.data(), mid.size(), candidate->sdp_mline_index(), sdp.data(),
                     sdp.size(), ufrag.data(), ufrag.size());
  }
  void OnConnectionChange(webrtc::PeerConnectionInterface::PeerConnectionState state) override {
    awr_pc_state(events_, static_cast<int32_t>(state));
  }

 private:
  void* const events_;
};

class Described : public webrtc::CreateSessionDescriptionObserver {
 public:
  explicit Described(void* completion) : completion_(completion) {}
  void OnSuccess(webrtc::SessionDescriptionInterface* desc) override {
    std::unique_ptr<webrtc::SessionDescriptionInterface> owned(desc);
    std::string sdp;
    owned->ToString(&sdp);
    complete(completion_, true, sdp);
  }
  void OnFailure(webrtc::RTCError error) override {
    complete(completion_, false, error.message());
  }

 private:
  void* const completion_;
};

class LocalSet : public webrtc::SetLocalDescriptionObserverInterface {
 public:
  explicit LocalSet(void* completion) : completion_(completion) {}
  void OnSetLocalDescriptionComplete(webrtc::RTCError error) override {
    complete(completion_, error.ok(), error.message());
  }

 private:
  void* const completion_;
};

class RemoteSet : public webrtc::SetRemoteDescriptionObserverInterface {
 public:
  explicit RemoteSet(void* completion) : completion_(completion) {}
  void OnSetRemoteDescriptionComplete(webrtc::RTCError error) override {
    complete(completion_, error.ok(), error.message());
  }

 private:
  void* const completion_;
};

class StatsDelivered : public webrtc::RTCStatsCollectorCallback {
 public:
  explicit StatsDelivered(void* completion) : completion_(completion) {}
  void OnStatsDelivered(
      const webrtc::scoped_refptr<const webrtc::RTCStatsReport>& report) override {
    complete(completion_, true, report->ToJson());
  }

 private:
  void* const completion_;
};

}  // namespace

struct AwrPc {
  std::unique_ptr<Observer> observer;
  webrtc::scoped_refptr<webrtc::PeerConnectionInterface> pc;
  // The transceivers by number, in the order first seen: a transceiver keeps its proxy for the
  // connection's life, so the pointer tells it apart.
  std::mutex lock;
  std::vector<webrtc::scoped_refptr<webrtc::RtpTransceiverInterface>> transceivers;
  // The parameters last read of each sender, which `SetParameters` must be given back.
  std::vector<std::optional<webrtc::RtpParameters>> parameters;

  uint32_t number(const webrtc::scoped_refptr<webrtc::RtpTransceiverInterface>& transceiver) {
    for (size_t i = 0; i < transceivers.size(); ++i) {
      if (transceivers[i].get() == transceiver.get()) {
        return static_cast<uint32_t>(i);
      }
    }
    transceivers.push_back(transceiver);
    parameters.emplace_back();
    return static_cast<uint32_t>(transceivers.size() - 1);
  }

  webrtc::scoped_refptr<webrtc::RtpTransceiverInterface> at(uint32_t number) {
    std::lock_guard<std::mutex> held(lock);
    if (number >= transceivers.size()) {
      return nullptr;
    }
    return transceivers[number];
  }
};

namespace {
std::unique_ptr<webrtc::SessionDescriptionInterface> description_of(int32_t kind,
                                                                    AwrStr sdp,
                                                                    std::string* error) {
  auto type = sdp_type_of(kind);
  if (!type) {
    *error = "no such description kind";
    return nullptr;
  }
  if (*type == webrtc::SdpType::kRollback) {
    return webrtc::CreateRollbackSessionDescription();
  }
  webrtc::SdpParseError parse;
  auto made = webrtc::CreateSessionDescription(*type, text(sdp), &parse);
  if (made == nullptr) {
    *error = "the description could not be read: " + parse.description + " (" + parse.line + ")";
  }
  return made;
}
}  // namespace

namespace {
// What a camera or a pattern makes, as a track's source: each frame `Deliver` is given reaches
// every sink of the track, among them the encoders of the connections that send it.
class FrameSource : public webrtc::VideoTrackSource {
 public:
  // A screen's source is a screencast, which the encoder keeps sharp, giving up frames rather than
  // resolution when bandwidth runs short.
  explicit FrameSource(bool screencast = false)
      : VideoTrackSource(/*remote=*/false), screencast_(screencast) {}
  void Deliver(const webrtc::VideoFrame& frame) { broadcaster_.OnFrame(frame); }
  bool is_screencast() const override { return screencast_; }

 protected:
  webrtc::VideoSourceInterface<webrtc::VideoFrame>* source() override { return &broadcaster_; }

 private:
  const bool screencast_;
  webrtc::VideoBroadcaster broadcaster_;
};

// A camera through WebRTC's capture module (V4L2 on Linux), captured while the source lives: the
// last track of it gone, the module stops and its thread is joined.
class CameraSource : public FrameSource, public webrtc::VideoSinkInterface<webrtc::VideoFrame> {
 public:
  explicit CameraSource(webrtc::scoped_refptr<webrtc::VideoCaptureModule> module)
      : module_(std::move(module)) {
    module_->RegisterCaptureDataCallback(this);
  }
  ~CameraSource() override {
    module_->StopCapture();
    module_->DeRegisterCaptureDataCallback();
  }
  bool Start(const webrtc::VideoCaptureCapability& capability) {
    return module_->StartCapture(capability) == 0;
  }
  void OnFrame(const webrtc::VideoFrame& frame) override { Deliver(frame); }

 private:
  webrtc::scoped_refptr<webrtc::VideoCaptureModule> module_;
};

// Frames made here rather than by a camera, for checks: a grey ramp with a white bar that moves
// a step each frame, so a frame that arrives is known to be new and not black. Stamped with the
// capture clock, as a camera's are.
class PatternSource : public FrameSource {
 public:
  PatternSource(int width, int height, int fps, bool screencast = false)
      : FrameSource(screencast), width_(width), height_(height), fps_(fps) {
    thread_ = std::thread([this] { Run(); });
  }
  ~PatternSource() override {
    stop_ = true;
    thread_.join();
  }

 private:
  void Run() {
    const auto period = std::chrono::microseconds(1'000'000 / fps_);
    auto next = std::chrono::steady_clock::now();
    for (int64_t n = 0; !stop_; ++n) {
      auto buffer = webrtc::I420Buffer::Create(width_, height_);
      const int bar = static_cast<int>((n * 8) % width_);
      // Grey: the chroma planes at their middle.
      webrtc::I420Buffer::SetBlack(buffer.get());
      for (int y = 0; y < height_; ++y) {
        uint8_t* row = buffer->MutableDataY() + y * buffer->StrideY();
        for (int x = 0; x < width_; ++x) {
          row[x] = (x >= bar && x < bar + 16) ? 235 : static_cast<uint8_t>(16 + 200 * x / width_);
        }
      }
      Deliver(webrtc::VideoFrame::Builder()
                  .set_video_frame_buffer(buffer)
                  .set_timestamp_us(webrtc::TimeMicros())
                  .set_rotation(webrtc::kVideoRotation_0)
                  .build());
      next += period;
      std::this_thread::sleep_until(next);
    }
  }

  const int width_;
  const int height_;
  const int fps_;
  std::atomic<bool> stop_{false};
  std::thread thread_;
};

// Hands each frame of a track to Rust upright as BGRA (`awr_frame`), mirrored when asked, as the
// user's own camera is shown to them.
class FrameSink : public webrtc::VideoSinkInterface<webrtc::VideoFrame> {
 public:
  FrameSink(void* context, bool mirror, int max_width, int max_height)
      : context_(context), mirror_(mirror), max_width_(max_width), max_height_(max_height) {}
  void OnFrame(const webrtc::VideoFrame& frame) override {
    webrtc::scoped_refptr<webrtc::I420BufferInterface> buffer =
        frame.video_frame_buffer()->ToI420();
    if (buffer == nullptr) {
      return;
    }
    if (frame.rotation() != webrtc::kVideoRotation_0) {
      buffer = webrtc::I420Buffer::Rotate(*buffer, frame.rotation());
    }
    // Scaled within the bound, keeping its shape, before it is converted and crosses.
    const double scale =
        std::min({1.0, max_width_ > 0 ? static_cast<double>(max_width_) / buffer->width() : 1.0,
                  max_height_ > 0 ? static_cast<double>(max_height_) / buffer->height() : 1.0});
    if (scale < 1.0) {
      const int scaled_width = std::max(2, static_cast<int>(buffer->width() * scale) & ~1);
      const int scaled_height = std::max(2, static_cast<int>(buffer->height() * scale) & ~1);
      auto scaled = webrtc::I420Buffer::Create(scaled_width, scaled_height);
      scaled->ScaleFrom(*buffer);
      buffer = scaled;
    }
    const int width = buffer->width();
    const int height = buffer->height();
    const int stride = width * 4;
    bgra_.resize(static_cast<size_t>(stride) * height);
    libyuv::I420ToARGB(buffer->DataY(), buffer->StrideY(), buffer->DataU(), buffer->StrideU(),
                       buffer->DataV(), buffer->StrideV(), bgra_.data(), stride, width, height);
    const uint8_t* shown = bgra_.data();
    if (mirror_) {
      mirrored_.resize(bgra_.size());
      libyuv::ARGBMirror(bgra_.data(), stride, mirrored_.data(), stride, width, height);
      shown = mirrored_.data();
    }
    awr_frame(context_, shown, bgra_.size(), width, height, frame.timestamp_us());
  }

 private:
  void* const context_;
  const bool mirror_;
  const int max_width_;
  const int max_height_;
  // Kept between frames, which are mostly of one size, so a frame allocates nothing.
  std::vector<uint8_t> bgra_;
  std::vector<uint8_t> mirrored_;
};
}  // namespace

namespace {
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

// A screen, or a window, the user picks in the desktop's own picker (xdg-desktop-portal's
// ScreenCast, its frames over PipeWire), captured on a thread of its own up to `AWR_SCREEN_FPS`
// while the source lives. The portal answers through D-Bus calls whose replies are dispatched on
// the thread's default GLib main context, which that thread makes and iterates. What becomes of the share is told to `events` (`awr_share_state`), and
// `awr_share_done` lets Rust free `events` once the thread is joined.
class ScreenSource : public FrameSource, public webrtc::DesktopCapturer::Callback {
 public:
  explicit ScreenSource(void* events) : FrameSource(/*screencast=*/true), events_(events) {
    thread_ = std::thread([this] { Run(); });
  }
  ~ScreenSource() override {
    stop_ = true;
    thread_.join();
    awr_share_done(events_);
  }

  void OnCaptureResult(webrtc::DesktopCapturer::Result result,
                       std::unique_ptr<webrtc::DesktopFrame> frame) override {
    switch (result) {
      case webrtc::DesktopCapturer::Result::SUCCESS:
        Show(*frame);
        return;
      case webrtc::DesktopCapturer::Result::ERROR_TEMPORARY:
        // The picker is open, or the stream not yet flowing.
        return;
      case webrtc::DesktopCapturer::Result::ERROR_PERMANENT:
        ended_ = true;
        return;
    }
  }

 private:
  void Run() {
    GMainContext* context = g_main_context_new();
    g_main_context_push_thread_default(context);
    {
      webrtc::DesktopCaptureOptions options;
      options.set_allow_pipewire(true);
      options.set_screencast_stream(webrtc::SharedScreenCastStream::CreateDefault());
      PortalCapturer capturer(options);
      capturer.SetMaxFrameRate(AWR_SCREEN_FPS);
      capturer.Start(this);
      const auto period = std::chrono::microseconds(1'000'000 / AWR_SCREEN_FPS);
      auto next = std::chrono::steady_clock::now();
      while (!stop_ && !ended_) {
        while (g_main_context_iteration(context, 0)) {
        }
        capturer.CaptureFrame();
        next += period;
        std::this_thread::sleep_until(next);
      }
      if (ended_) {
        Tell(capturer.response == webrtc::xdg_portal::RequestResponse::kUserCancelled
                 ? AWR_SHARE_DECLINED
                 : AWR_SHARE_ENDED);
      }
    }
    g_main_context_pop_thread_default(context);
    g_main_context_unref(context);
  }

  void Show(const webrtc::DesktopFrame& frame) {
    const int width = frame.size().width();
    const int height = frame.size().height();
    if (width <= 0 || height <= 0) {
      return;
    }
    auto buffer = webrtc::I420Buffer::Create(width, height);
    libyuv::ARGBToI420(frame.data(), frame.stride(), buffer->MutableDataY(), buffer->StrideY(),
                       buffer->MutableDataU(), buffer->StrideU(), buffer->MutableDataV(),
                       buffer->StrideV(), width, height);
    Deliver(webrtc::VideoFrame::Builder()
                .set_video_frame_buffer(buffer)
                .set_timestamp_us(webrtc::TimeMicros())
                .set_rotation(webrtc::kVideoRotation_0)
                .build());
    if (!started_) {
      started_ = true;
      Tell(AWR_SHARE_STARTED);
    }
  }

  void Tell(int32_t state) { awr_share_state(events_, state); }

  void* const events_;
  std::atomic<bool> stop_{false};
  // Only the capture thread reads and writes these.
  bool ended_ = false;
  bool started_ = false;
  std::thread thread_;
};

// The pattern as a screen, for checks: started at once, as a portal whose user picked a screen.
class ScreenPatternSource : public PatternSource {
 public:
  explicit ScreenPatternSource(void* events)
      : PatternSource(AWR_CAMERA_WIDTH, AWR_CAMERA_HEIGHT, AWR_SCREEN_FPS, /*screencast=*/true),
        events_(events) {
    awr_share_state(events_, AWR_SHARE_STARTED);
  }
  ~ScreenPatternSource() override { awr_share_done(events_); }

 private:
  void* const events_;
};
}  // namespace

struct AwrSink {
  webrtc::scoped_refptr<webrtc::VideoTrackInterface> track;
  std::unique_ptr<FrameSink> sink;
};

extern "C" {

AwrFactory* awr_factory_create(int32_t audio, double tone_hz, void* played, void* cues_played) {
  static std::once_flag initialized;
  std::call_once(initialized, [] {
    webrtc::LoggingConfig logging;
    logging.set_min_severity(webrtc::LS_WARNING);
    logging.set_debug_severity(webrtc::LS_NONE);
    logging.set_log_to_stderr(false);
    logging.AddSink(std::make_unique<ToRust>());
    webrtc::InitializeLogging(std::move(logging));
    webrtc::InitializeSSL();
  });
  auto made = std::make_unique<AwrFactory>();
  made->tone = audio == AWR_AUDIO_TONE;
  made->network = webrtc::Thread::CreateWithSocketServer();
  made->network->SetName("aspen-webrtc-network", nullptr);
  made->signaling = webrtc::Thread::Create();
  made->signaling->SetName("aspen-webrtc-signaling", nullptr);
  if (!made->network->Start() || !made->signaling->Start()) {
    return nullptr;
  }
  webrtc::Environment env = webrtc::CreateEnvironment();
  // The audio device module is made on the thread that drives it, the worker's, which is the
  // network thread.
  made->adm = made->network->BlockingCall([&]() -> webrtc::scoped_refptr<webrtc::AudioDeviceModule> {
    if (audio == AWR_AUDIO_TONE) {
      return webrtc::TestAudioDeviceModule::Create(
          env, std::make_unique<ToneCapturer>(tone_hz), std::make_unique<LevelRenderer>(played));
    }
    return webrtc::CreateAudioDeviceModule(env, webrtc::AudioDeviceModule::kPlatformDefaultAudio);
  });
  if (made->adm == nullptr) {
    return nullptr;
  }
  made->cues = std::make_unique<CuePlayer>();
  made->network->BlockingCall([&] {
    made->cue_alive = webrtc::PendingTaskSafetyFlag::Create();
    webrtc::scoped_refptr<webrtc::AudioDeviceModule> cues =
        audio == AWR_AUDIO_TONE
            ? webrtc::TestAudioDeviceModule::Create(env, nullptr,
                                                    std::make_unique<LevelRenderer>(cues_played))
            : webrtc::CreateAudioDeviceModule(env, webrtc::AudioDeviceModule::kPlatformDefaultAudio);
    if (cues == nullptr || cues->Init() != 0 || cues->RegisterAudioCallback(made->cues.get()) != 0 ||
        cues->SetPlayoutDevice(0) != 0) {
      RTC_LOG(LS_WARNING) << "the call's cues have no audio device module, and are not played";
      return;
    }
    made->cue_adm = cues;
  });
  webrtc::PeerConnectionFactoryDependencies deps;
  deps.network_thread = made->network.get();
  deps.signaling_thread = made->signaling.get();
  deps.env = env;
  deps.adm = made->adm;
  deps.audio_encoder_factory = webrtc::CreateBuiltinAudioEncoderFactory();
  deps.audio_decoder_factory = webrtc::CreateBuiltinAudioDecoderFactory();
  made->apm = webrtc::BuiltinAudioProcessingBuilder().Build(env);
  if (made->apm == nullptr) {
    return nullptr;
  }
  deps.audio_processing_builder = webrtc::CustomAudioProcessing(made->apm);
  deps.video_encoder_factory = std::make_unique<webrtc::VideoEncoderFactoryTemplate<
      webrtc::LibvpxVp8EncoderTemplateAdapter, webrtc::LibvpxVp9EncoderTemplateAdapter,
      webrtc::LibaomAv1EncoderTemplateAdapter>>();
  deps.video_decoder_factory = std::make_unique<webrtc::VideoDecoderFactoryTemplate<
      webrtc::LibvpxVp8DecoderTemplateAdapter, webrtc::LibvpxVp9DecoderTemplateAdapter,
      webrtc::Dav1dDecoderTemplateAdapter>>();
  webrtc::EnableMedia(deps);
  made->factory = webrtc::CreateModularPeerConnectionFactory(std::move(deps));
  if (made->factory == nullptr) {
    return nullptr;
  }
  return made.release();
}

void awr_factory_destroy(AwrFactory* factory) {
  if (factory == nullptr) {
    return;
  }
  factory->factory = nullptr;
  // The modules are released on their own thread, as they were made.
  factory->network->BlockingCall([&] {
    factory->adm = nullptr;
    factory->cue_alive->SetNotAlive();
    if (factory->cue_adm != nullptr) {
      factory->cue_adm->StopPlayout();
      factory->cue_adm->Terminate();
      factory->cue_adm = nullptr;
    }
  });
  delete factory;
}

namespace {

// Stops the cues' playout once none has played for a quarter of a second, long enough for the
// device to have played out what it was given; checks again a quarter second later until then.
void StopCuesWhenDone(AwrFactory* factory, bool idle_before) {
  const bool idle = factory->cues->Idle();
  if (idle && idle_before) {
    factory->cue_adm->StopPlayout();
    factory->cue_playout = false;
    return;
  }
  factory->network->PostDelayedTask(
      webrtc::SafeTask(factory->cue_alive, [factory, idle] { StopCuesWhenDone(factory, idle); }),
      webrtc::TimeDelta::Millis(250));
}

}  // namespace

void awr_factory_play(AwrFactory* factory, const int16_t* samples, size_t count) {
  factory->network->BlockingCall([&] {
    if (factory->cue_adm == nullptr) {
      return;
    }
    factory->cues->Add(std::vector<int16_t>(samples, samples + count));
    if (factory->cue_playout) {
      return;
    }
    if (factory->cue_adm->InitPlayout() != 0 || factory->cue_adm->StartPlayout() != 0) {
      RTC_LOG(LS_WARNING) << "the call's cues could not start playing";
      return;
    }
    factory->cue_playout = true;
    StopCuesWhenDone(factory, false);
  });
}

AwrTrack* awr_factory_microphone(AwrFactory* factory, AwrStr id) {
  webrtc::AudioOptions options;
  options.echo_cancellation = true;
  // A tone is steady, which noise suppression learns as noise and fades, and gain control
  // levels; a check measures the tone as sent.
  options.auto_gain_control = !factory->tone;
  options.noise_suppression = !factory->tone;
  options.highpass_filter = true;
  auto source = factory->factory->CreateAudioSource(options);
  auto track = factory->factory->CreateAudioTrack(text(id), source.get());
  if (track == nullptr) {
    return nullptr;
  }
  return new AwrTrack{track};
}

void awr_factory_set_input_volume(AwrFactory* factory, double gain) {
  auto config = factory->apm->GetConfig();
  config.capture_level_adjustment.enabled = gain != 1.0;
  config.capture_level_adjustment.post_gain_factor = static_cast<float>(gain);
  factory->apm->ApplyConfig(config);
}

int32_t awr_factory_devices(AwrFactory* factory, int32_t recording, void* out) {
  return factory->network->BlockingCall([&]() -> int32_t {
    auto* adm = factory->adm.get();
    const int16_t count = recording ? adm->RecordingDevices() : adm->PlayoutDevices();
    if (count < 0) {
      return 0;
    }
    for (int16_t i = 0; i < count; ++i) {
      char name[webrtc::kAdmMaxDeviceNameSize] = {};
      char guid[webrtc::kAdmMaxGuidSize] = {};
      const int32_t read = recording ? adm->RecordingDeviceName(i, name, guid)
                                     : adm->PlayoutDeviceName(i, name, guid);
      if (read != 0) {
        continue;
      }
      awr_device(out, i, name, strnlen(name, sizeof(name)), guid, strnlen(guid, sizeof(guid)));
    }
    return 1;
  });
}

int32_t awr_factory_use_device(AwrFactory* factory, int32_t recording, int32_t index) {
  return factory->network->BlockingCall([&]() -> int32_t {
    auto* adm = factory->adm.get();
    const uint16_t device = index < 0 ? 0 : static_cast<uint16_t>(index);
    if (recording) {
      const bool running = adm->Recording();
      if (running) {
        adm->StopRecording();
      }
      const bool set = adm->SetRecordingDevice(device) == 0;
      if (running) {
        adm->InitRecording();
        adm->StartRecording();
      }
      return set ? 1 : 0;
    }
    bool set = true;
    for (auto* module : {adm, factory->cue_adm.get()}) {
      if (module == nullptr) {
        continue;
      }
      const bool running = module->Playing();
      if (running) {
        module->StopPlayout();
      }
      set = module->SetPlayoutDevice(device) == 0 && set;
      if (running) {
        module->InitPlayout();
        module->StartPlayout();
      }
    }
    return set ? 1 : 0;
  });
}

AwrPc* awr_pc_create(AwrFactory* factory,
                     const AwrIceServer* servers,
                     size_t server_count,
                     int32_t relay_only,
                     void* events,
                     void* error) {
  webrtc::PeerConnectionInterface::RTCConfiguration config;
  config.sdp_semantics = webrtc::SdpSemantics::kUnifiedPlan;
  config.bundle_policy = webrtc::PeerConnectionInterface::kBundlePolicyMaxBundle;
  config.rtcp_mux_policy = webrtc::PeerConnectionInterface::kRtcpMuxPolicyRequire;
  config.type = relay_only ? webrtc::PeerConnectionInterface::kRelay
                           : webrtc::PeerConnectionInterface::kAll;
  config.servers = servers_of(servers, server_count);
  auto made = std::make_unique<AwrPc>();
  made->observer = std::make_unique<Observer>(events);
  webrtc::PeerConnectionDependencies deps(made->observer.get());
  auto pc = factory->factory->CreatePeerConnectionOrError(config, std::move(deps));
  if (!pc.ok()) {
    fail(error, pc.error());
    return nullptr;
  }
  made->pc = pc.MoveValue();
  return made.release();
}

void awr_pc_destroy(AwrPc* pc) {
  if (pc == nullptr) {
    return;
  }
  pc->pc->Close();
  {
    std::lock_guard<std::mutex> held(pc->lock);
    pc->transceivers.clear();
  }
  pc->pc = nullptr;
  delete pc;
}

void awr_pc_create_offer(AwrPc* pc, int32_t ice_restart, void* completion) {
  webrtc::PeerConnectionInterface::RTCOfferAnswerOptions options;
  options.ice_restart = ice_restart != 0;
  pc->pc->CreateOffer(webrtc::make_ref_counted<Described>(completion).get(), options);
}

void awr_pc_create_answer(AwrPc* pc, void* completion) {
  pc->pc->CreateAnswer(webrtc::make_ref_counted<Described>(completion).get(),
                       webrtc::PeerConnectionInterface::RTCOfferAnswerOptions());
}


void awr_pc_set_local_description(AwrPc* pc, int32_t kind, AwrStr sdp, void* completion) {
  std::string error;
  auto description = description_of(kind, sdp, &error);
  if (description == nullptr) {
    complete(completion, false, error);
    return;
  }
  pc->pc->SetLocalDescription(std::move(description),
                              webrtc::make_ref_counted<LocalSet>(completion));
}

void awr_pc_set_remote_description(AwrPc* pc, int32_t kind, AwrStr sdp, void* completion) {
  std::string error;
  auto description = description_of(kind, sdp, &error);
  if (description == nullptr) {
    complete(completion, false, error);
    return;
  }
  pc->pc->SetRemoteDescription(std::move(description),
                               webrtc::make_ref_counted<RemoteSet>(completion));
}

void awr_pc_add_ice_candidate(AwrPc* pc,
                              AwrStr mid,
                              int32_t mline_index,
                              AwrStr candidate,
                              void* completion) {
  webrtc::SdpParseError parse;
  auto made = webrtc::IceCandidate::Create(text(mid), mline_index, text(candidate), &parse);
  if (made == nullptr) {
    complete(completion, false, "the candidate could not be read: " + parse.description);
    return;
  }
  pc->pc->AddIceCandidate(std::move(made), std::function<void(webrtc::RTCError)>(
                                               [completion](webrtc::RTCError error) {
                                                 complete(completion, error.ok(), error.message());
                                               }));
}

void awr_pc_stats(AwrPc* pc, int32_t of, uint32_t transceiver, void* completion) {
  auto callback = webrtc::make_ref_counted<StatsDelivered>(completion);
  if (of == 0) {
    pc->pc->GetStats(callback.get());
    return;
  }
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    complete(completion, false, "no such transceiver");
    return;
  }
  if (of == 1) {
    pc->pc->GetStats(found->sender(), callback);
  } else {
    pc->pc->GetStats(found->receiver(), callback);
  }
}

int32_t awr_pc_local_description(AwrPc* pc, void* sdp) {
  const webrtc::SessionDescriptionInterface* local = pc->pc->local_description();
  if (local == nullptr) {
    return -1;
  }
  std::string written;
  local->ToString(&written);
  set(sdp, written);
  return kind_of(local->GetType());
}

int32_t awr_pc_signaling_state(AwrPc* pc) {
  return static_cast<int32_t>(pc->pc->signaling_state());
}

int32_t awr_pc_connection_state(AwrPc* pc) {
  return static_cast<int32_t>(pc->pc->peer_connection_state());
}

int64_t awr_pc_add_transceiver(AwrPc* pc,
                               int32_t kind,
                               AwrTrack* track,
                               int32_t direction,
                               AwrStr stream_id,
                               const AwrEncoding* encodings,
                               size_t encoding_count,
                               void* error) {
  webrtc::RtpTransceiverInit init;
  init.direction = direction_of(direction);
  if (stream_id.len > 0) {
    init.stream_ids.push_back(text(stream_id));
  }
  for (size_t i = 0; i < encoding_count; ++i) {
    webrtc::RtpEncodingParameters encoding;
    apply(encodings[i], encoding);
    init.send_encodings.push_back(std::move(encoding));
  }
  auto made = track != nullptr
                  ? pc->pc->AddTransceiver(track->track, init)
                  : pc->pc->AddTransceiver(
                        kind == 0 ? webrtc::MediaType::AUDIO : webrtc::MediaType::VIDEO, init);
  if (!made.ok()) {
    fail(error, made.error());
    return -1;
  }
  std::lock_guard<std::mutex> held(pc->lock);
  return pc->number(made.value());
}

int32_t awr_pc_transceiver_mid(AwrPc* pc, uint32_t transceiver, void* mid) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    return 0;
  }
  auto read = found->mid();
  if (!read || read->empty()) {
    return 0;
  }
  set(mid, *read);
  return 1;
}

int64_t awr_pc_transceiver_by_mid(AwrPc* pc, AwrStr mid) {
  const std::string wanted = text(mid);
  for (const auto& transceiver : pc->pc->GetTransceivers()) {
    auto read = transceiver->mid();
    if (read && *read == wanted) {
      std::lock_guard<std::mutex> held(pc->lock);
      return pc->number(transceiver);
    }
  }
  return -1;
}

int32_t awr_pc_set_direction(AwrPc* pc, uint32_t transceiver, int32_t direction, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  auto result = found->SetDirectionWithError(direction_of(direction));
  if (!result.ok()) {
    fail(error, result);
    return 0;
  }
  return 1;
}

int32_t awr_pc_stop_transceiver(AwrPc* pc, uint32_t transceiver, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  auto result = found->StopStandard();
  if (!result.ok()) {
    fail(error, result);
    return 0;
  }
  return 1;
}

int32_t awr_pc_remove_track(AwrPc* pc, uint32_t transceiver, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  auto result = pc->pc->RemoveTrackOrError(found->sender());
  if (!result.ok()) {
    fail(error, result);
    return 0;
  }
  return 1;
}

int32_t awr_pc_replace_track(AwrPc* pc, uint32_t transceiver, AwrTrack* track, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  if (!found->sender()->SetTrack(track != nullptr ? track->track.get() : nullptr)) {
    set(error, "the sender's track could not be replaced");
    return 0;
  }
  return 1;
}

int32_t awr_pc_sender_parameters(AwrPc* pc, uint32_t transceiver, void* out, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  webrtc::RtpParameters read = found->sender()->GetParameters();
  for (const auto& encoding : read.encodings) {
    tell(out, encoding);
  }
  std::lock_guard<std::mutex> held(pc->lock);
  pc->parameters[transceiver] = std::move(read);
  return 1;
}

int32_t awr_pc_set_sender_parameters(AwrPc* pc,
                                     uint32_t transceiver,
                                     const AwrEncoding* encodings,
                                     size_t encoding_count,
                                     void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  std::optional<webrtc::RtpParameters> kept;
  {
    std::lock_guard<std::mutex> held(pc->lock);
    kept = std::move(pc->parameters[transceiver]);
    pc->parameters[transceiver].reset();
  }
  webrtc::RtpParameters written = kept ? std::move(*kept) : found->sender()->GetParameters();
  for (size_t i = 0; i < encoding_count && i < written.encodings.size(); ++i) {
    apply(encodings[i], written.encodings[i]);
  }
  auto result = found->sender()->SetParameters(written);
  if (!result.ok()) {
    fail(error, result);
    return 0;
  }
  return 1;
}

AwrTrack* awr_pc_receiver_track(AwrPc* pc, uint32_t transceiver) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    return nullptr;
  }
  auto track = found->receiver()->track();
  if (track == nullptr) {
    return nullptr;
  }
  return new AwrTrack{track};
}

int32_t awr_pc_set_receiver_volume(AwrPc* pc, uint32_t transceiver, double volume, void* error) {
  auto found = pc->at(transceiver);
  if (found == nullptr) {
    set(error, "no such transceiver");
    return 0;
  }
  auto track = found->receiver()->track();
  if (track == nullptr || track->kind() != webrtc::MediaStreamTrackInterface::kAudioKind) {
    set(error, "the transceiver receives no audio");
    return 0;
  }
  auto* audio = static_cast<webrtc::AudioTrackInterface*>(track.get());
  audio->GetSource()->SetVolume(volume);
  return 1;
}

int32_t awr_pc_set_configuration(AwrPc* pc,
                                 const AwrIceServer* servers,
                                 size_t server_count,
                                 int32_t relay_only,
                                 void* error) {
  auto config = pc->pc->GetConfiguration();
  config.servers = servers_of(servers, server_count);
  config.type = relay_only ? webrtc::PeerConnectionInterface::kRelay
                           : webrtc::PeerConnectionInterface::kAll;
  auto result = pc->pc->SetConfiguration(config);
  if (!result.ok()) {
    fail(error, result);
    return 0;
  }
  return 1;
}

AwrDc* awr_pc_create_data_channel(AwrPc* pc, AwrStr label, void* events, void* error) {
  webrtc::DataChannelInit init;
  init.ordered = true;
  auto made = pc->pc->CreateDataChannelOrError(text(label), &init);
  if (!made.ok()) {
    fail(error, made.error());
    return nullptr;
  }
  auto* dc = new AwrDc{made.MoveValue(), nullptr, 0};
  awr_dc_observe(dc, events);
  return dc;
}

void awr_dc_observe(AwrDc* dc, void* events) {
  dc->observer = std::make_unique<ChannelObserver>(dc->channel.get(), events);
  dc->observer->set_threshold(dc->threshold);
  dc->channel->RegisterObserver(dc->observer.get());
}

int32_t awr_dc_send(AwrDc* dc, int32_t binary, const uint8_t* data, size_t len) {
  if (dc->channel->state() != webrtc::DataChannelInterface::kOpen) {
    return 0;
  }
  webrtc::CopyOnWriteBuffer buffer(data, len);
  return dc->channel->Send(webrtc::DataBuffer(buffer, binary != 0)) ? 1 : 0;
}

uint64_t awr_dc_buffered_amount(AwrDc* dc) {
  return dc->channel->buffered_amount();
}

void awr_dc_set_low_threshold(AwrDc* dc, uint64_t bytes) {
  dc->threshold = bytes;
  if (dc->observer) {
    dc->observer->set_threshold(bytes);
  }
}

int32_t awr_dc_state(AwrDc* dc) {
  return static_cast<int32_t>(dc->channel->state());
}

void awr_dc_close(AwrDc* dc) {
  dc->channel->Close();
}

void awr_dc_destroy(AwrDc* dc) {
  if (dc == nullptr) {
    return;
  }
  if (dc->observer) {
    dc->channel->UnregisterObserver();
  }
  delete dc;
}

void awr_track_id(AwrTrack* track, void* id) {
  set(id, track->track->id());
}

void awr_track_destroy(AwrTrack* track) {
  delete track;
}

int32_t awr_cameras(void* out) {
  std::unique_ptr<webrtc::VideoCaptureModule::DeviceInfo> info(
      webrtc::VideoCaptureFactory::CreateDeviceInfo());
  if (info == nullptr) {
    return 0;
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
  return 1;
}

AwrTrack* awr_factory_camera(AwrFactory* factory, AwrStr id, AwrStr device, void* error) {
  std::unique_ptr<webrtc::VideoCaptureModule::DeviceInfo> info(
      webrtc::VideoCaptureFactory::CreateDeviceInfo());
  if (info == nullptr) {
    set(error, "cameras cannot be listed");
    return nullptr;
  }
  const std::string unique = text(device);
  auto module = webrtc::VideoCaptureFactory::Create(unique.c_str());
  if (module == nullptr) {
    set(error, "the camera could not be opened");
    return nullptr;
  }
  webrtc::VideoCaptureCapability wanted;
  wanted.width = AWR_CAMERA_WIDTH;
  wanted.height = AWR_CAMERA_HEIGHT;
  wanted.maxFPS = AWR_CAMERA_FPS;
  wanted.videoType = webrtc::VideoType::kI420;
  webrtc::VideoCaptureCapability capability;
  if (info->GetBestMatchedCapability(unique.c_str(), wanted, capability) < 0) {
    capability = wanted;
  }
  auto source = webrtc::make_ref_counted<CameraSource>(module);
  if (!source->Start(capability)) {
    set(error, "the camera would not start");
    return nullptr;
  }
  factory->signaling->BlockingCall(
      [&] { source->SetState(webrtc::MediaSourceInterface::kLive); });
  auto track = factory->factory->CreateVideoTrack(source, text(id));
  if (track == nullptr) {
    set(error, "WebRTC made no track of the camera");
    return nullptr;
  }
  return new AwrTrack{track};
}

AwrTrack* awr_factory_pattern(AwrFactory* factory, AwrStr id) {
  auto source = webrtc::make_ref_counted<PatternSource>(AWR_CAMERA_WIDTH, AWR_CAMERA_HEIGHT,
                                                        AWR_CAMERA_FPS);
  factory->signaling->BlockingCall(
      [&] { source->SetState(webrtc::MediaSourceInterface::kLive); });
  auto track = factory->factory->CreateVideoTrack(source, text(id));
  if (track == nullptr) {
    return nullptr;
  }
  return new AwrTrack{track};
}

AwrTrack* awr_factory_screen(AwrFactory* factory, AwrStr id, int32_t pattern, void* events) {
  webrtc::scoped_refptr<FrameSource> source;
  if (pattern != 0) {
    source = webrtc::make_ref_counted<ScreenPatternSource>(events);
  } else {
    source = webrtc::make_ref_counted<ScreenSource>(events);
  }
  factory->signaling->BlockingCall(
      [&] { source->SetState(webrtc::MediaSourceInterface::kLive); });
  auto track = factory->factory->CreateVideoTrack(source, text(id));
  if (track == nullptr) {
    return nullptr;
  }
  return new AwrTrack{track};
}

AwrSink* awr_track_watch(AwrTrack* track,
                         int32_t mirror,
                         int32_t max_width,
                         int32_t max_height,
                         void* context) {
  if (track->track->kind() != webrtc::MediaStreamTrackInterface::kVideoKind) {
    return nullptr;
  }
  auto* sink = new AwrSink{
      webrtc::scoped_refptr<webrtc::VideoTrackInterface>(
          static_cast<webrtc::VideoTrackInterface*>(track->track.get())),
      std::make_unique<FrameSink>(context, mirror != 0, max_width, max_height)};
  sink->track->AddOrUpdateSink(sink->sink.get(), webrtc::VideoSinkWants());
  return sink;
}

void awr_sink_destroy(AwrSink* sink) {
  if (sink == nullptr) {
    return;
  }
  sink->track->RemoveSink(sink->sink.get());
  delete sink;
}

}  // extern "C"
