// The shim's implementation over WebRTC's native API (`shim.h` says what crosses and how).

#include "shim.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <thread>
#include <string>
#include <utility>
#include <vector>

#include "api/audio/audio_device.h"
#include "api/audio/audio_mixer.h"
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
#include "api/video/color_space.h"
#include "api/video/encoded_image.h"
#include "api/video_codecs/video_decoder.h"
#include "api/video_codecs/video_decoder_factory_template.h"
#include "api/video_codecs/video_decoder_factory_template_dav1d_adapter.h"
#include "api/video_codecs/video_decoder_factory_template_libvpx_vp8_adapter.h"
#include "api/video_codecs/video_decoder_factory_template_libvpx_vp9_adapter.h"
#include "api/video_codecs/video_encoder_factory_template.h"
#include "api/video_codecs/video_encoder_factory_template_libaom_av1_adapter.h"
#include "api/video_codecs/video_encoder_factory_template_libvpx_vp8_adapter.h"
#include "api/video_codecs/video_encoder_factory_template_libvpx_vp9_adapter.h"
#include "modules/audio_device/include/test_audio_device.h"
#include "modules/audio_mixer/audio_mixer_impl.h"
#include "modules/video_coding/codecs/av1/dav1d_decoder.h"
#include "modules/video_coding/codecs/vp8/include/vp8.h"
#include "modules/video_coding/codecs/vp9/include/vp9.h"
#include "modules/video_coding/include/video_error_codes.h"
#include "modules/desktop_capture/desktop_capturer.h"
#include "modules/desktop_capture/desktop_frame.h"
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
#include "platform.h"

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

// What a microphone in the same room as a factory's speakers hears of them (`AWR_AUDIO_ROOM`):
// everything its call plays, the cues among it, at half its level and a fixed `kDelay` later, as
// a room's echo is. The delay is counted in samples on both sides, not by when each side's thread
// happens to run, so the echo's path holds still as a room's does. A check of echo cancellation
// sends what such a microphone captures and measures what of the room reaches the other side.
class Room {
 public:
  void Played(std::span<const int16_t> data) {
    std::lock_guard<std::mutex> held(mutex_);
    for (const int16_t sample : data) {
      air_[written_ % kHeld] = sample;
      ++written_;
    }
  }

  // Adds to `data` what the room holds of the next `data.size()` samples: silence until the
  // speakers have played `kDelay` samples, and wherever they have fallen behind the microphone.
  void Heard(std::span<int16_t> data) {
    std::lock_guard<std::mutex> held(mutex_);
    if (!hearing_ && written_ >= kDelay) {
      hearing_ = true;
      heard_ = written_ - kDelay;
    }
    if (hearing_ && written_ - heard_ >= kHeld) {
      heard_ = written_ - kDelay;
    }
    for (int16_t& sample : data) {
      if (hearing_) {
        if (heard_ < written_) {
          const double mixed = sample + air_[heard_ % kHeld] / 2.0;
          sample = static_cast<int16_t>(std::clamp(mixed, -32768.0, 32767.0));
        }
        ++heard_;
      }
    }
  }

 private:
  // A fiftieth of a second at 48 kHz, as from speakers a few metres off.
  static constexpr uint64_t kDelay = 960;
  // A second at 48 kHz: what was played longer ago than that is let go.
  static constexpr uint64_t kHeld = 48000;
  std::mutex mutex_;
  std::vector<int16_t> air_ = std::vector<int16_t>(kHeld);
  // Samples the speakers have played, and the next of them the microphone hears.
  uint64_t written_ = 0;
  uint64_t heard_ = 0;
  bool hearing_ = false;
};

// A tone of `hz` at a quarter of full scale, as a microphone, for checks: what arrives at the
// other side is then known. In a `room`, what the room holds is heard with it.
class ToneCapturer : public webrtc::TestAudioDeviceModule::Capturer {
 public:
  ToneCapturer(double hz, std::shared_ptr<Room> room) : hz_(hz), room_(std::move(room)) {}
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
      if (room_ != nullptr) {
        room_->Heard(data);
      }
      return samples;
    });
    return true;
  }

 private:
  static constexpr int kRate = 48000;
  const double hz_;
  const std::shared_ptr<Room> room_;
  double phase_ = 0;
};

// What a tone factory's speakers play goes nowhere, or into its `room` where it has one; what it
// plays is measured as it is mixed (`CueMixer`), where the call's voices are told from its cues.
class Speaker : public webrtc::TestAudioDeviceModule::Renderer {
 public:
  explicit Speaker(std::shared_ptr<Room> room) : room_(std::move(room)) {}
  int SamplingFrequency() const override { return kRate; }
  int NumChannels() const override { return 1; }
  bool Render(std::span<const int16_t> data) override {
    if (room_ != nullptr) {
      room_->Played(data);
    }
    return true;
  }

 private:
  static constexpr int kRate = 48000;
  const std::shared_ptr<Room> room_;
};

// Tells `played` the root mean square of what it is given, from 0 to 1, `window_ms` at a time;
// nothing where `played` is null.
class Meter {
 public:
  // The window of the call's voices: WebRTC's own 10 ms frame, each told alone, so a check can
  // place when a sound began to within one, as the game capture driver's measure of picture and
  // sound in step needs.
  static constexpr int kVoicesWindowMs = 10;
  // The window of the cues, which the checks count in tenths of a second.
  static constexpr int kCuesWindowMs = 100;

  Meter(void* played, int window_ms) : played_(played), window_ms_(window_ms) {}

  // `level` is the sum of the squares of `count` samples, each from -1 to 1, lasting `ms`.
  void Add(double level, size_t count, int ms) {
    if (played_ == nullptr) {
      return;
    }
    sum_ += level;
    counted_ += count;
    elapsed_ms_ += ms;
    if (elapsed_ms_ >= window_ms_) {
      awr_played(played_, counted_ == 0 ? 0 : std::sqrt(sum_ / counted_));
      sum_ = 0;
      counted_ = 0;
      elapsed_ms_ = 0;
    }
  }

 private:
  void* const played_;
  const int window_ms_;
  double sum_ = 0;
  size_t counted_ = 0;
  int elapsed_ms_ = 0;
};

// How a factory's speakers wake and sleep for its cues (`awr_factory_create`'s `AwrSpeaker`),
// as the TypeScript client's speakers do (`speakers.ts`).
struct SpeakerTiming {
  std::chrono::milliseconds wake;
  std::chrono::milliseconds keep_awake;
  std::chrono::milliseconds start_limit;
  std::chrono::milliseconds end_grace;
};

// The cues being played (`awr_factory_play`): each the samples of a sound, mono at 48 kHz, once
// or over and over until stopped, mixed into what the call plays by `CueMixer`, or by `CallAdm`
// while no call plays. No more than `kMaxPlayingPerSound` of one sound play at once, as the
// TypeScript client's `MAX_PLAYING_PER_SOUND` has it, so a burst of joins cannot pile up a din.
// What is mixed is told to `played`, where a tone factory has one.
//
// An output device that sleeps while idle (PipeWire suspends one after five seconds, a codec
// powers down, a wireless headset stops sending) drops what it is given while it wakes, so after
// a stretch in which the device took nothing (its first output, a playout started anew, or one
// the system suspended) the cues wait for it to have taken `wake` of output, counted in what it
// pulls, before they start. A cue whose output has not started within `start_limit` of being
// given is dropped rather than heard late, and one `end_grace` past its length without ending
// (an output that stalled) counts as ended, so it holds no place and keeps no playout open.
//
// The streams beside them (`awr_factory_add_stream`) are a media player's sound, pulled from Rust
// (`awr_stream_pull`) as the device asks, while active, and mixed in with the cues. They wait for a
// waking device as the cues do, taking nothing until it has woken, so a player's clock, which is
// what has been taken, waits with them.
class Cues {
 public:
  static constexpr size_t kMaxPlayingPerSound = 2;

  Cues(void* played, SpeakerTiming timing)
      : meter_(played, Meter::kCuesWindowMs), timing_(timing) {}

  // Starts `samples` as `sound`; answers its id, or 0 when as many of that sound play already.
  uint64_t Add(int32_t sound, std::vector<int16_t> samples, bool looped) {
    std::lock_guard<std::mutex> held(mutex_);
    const auto now = Clock::now();
    Prune(now);
    const auto playing = std::count_if(playing_.begin(), playing_.end(),
                                       [sound](const Cue& cue) { return cue.sound == sound; });
    if (samples.empty() || static_cast<size_t>(playing) >= kMaxPlayingPerSound) {
      return 0;
    }
    const uint64_t id = ++last_id_;
    playing_.push_back(Cue{id, sound, std::move(samples), looped, 0, now, std::nullopt});
    idle_since_.reset();
    return id;
  }

  void Stop(uint64_t id) {
    std::lock_guard<std::mutex> held(mutex_);
    std::erase_if(playing_, [id](const Cue& cue) { return cue.id == id; });
    NoteIdle(Clock::now());
  }

  bool Idle() {
    std::lock_guard<std::mutex> held(mutex_);
    Prune(Clock::now());
    return playing_.empty() && !AnyStreamActive();
  }

  // Adds a stream, inactive, pulled with `context`; answers its id.
  uint64_t AddStream(void* context) {
    std::lock_guard<std::mutex> held(mutex_);
    const uint64_t id = ++last_id_;
    streams_.push_back(Stream{id, context, false});
    return id;
  }

  void SetStreamActive(uint64_t id, bool active) {
    std::lock_guard<std::mutex> held(mutex_);
    for (Stream& stream : streams_) {
      if (stream.id == id) {
        stream.active = active;
      }
    }
    if (active) {
      idle_since_.reset();
    } else {
      NoteIdle(Clock::now());
    }
  }

  // Removes a stream; once this answers, its context is pulled no more.
  void RemoveStream(uint64_t id) {
    std::lock_guard<std::mutex> held(mutex_);
    std::erase_if(streams_, [id](const Stream& stream) { return stream.id == id; });
    NoteIdle(Clock::now());
  }

  // Whether no cue has played for `keep_awake`, after which a playout kept for the cues alone
  // may stop and its device sleep.
  bool AsleepEnough() {
    std::lock_guard<std::mutex> held(mutex_);
    const auto now = Clock::now();
    Prune(now);
    return playing_.empty() && !AnyStreamActive() && idle_since_.has_value() &&
           now - *idle_since_ >= timing_.keep_awake;
  }

  // Adds the cues' next stretch to `frame`, at its rate and in each of its channels; adds
  // nothing while no cue plays, or while the device is still waking.
  void MixInto(webrtc::AudioFrame* frame) {
    std::lock_guard<std::mutex> held(mutex_);
    const auto now = Clock::now();
    const size_t frames = frame->samples_per_channel();
    const int ms = frame->sample_rate_hz() > 0
                       ? static_cast<int>(frames * 1000 / frame->sample_rate_hz())
                       : 10;
    // The device took nothing for a while (a playout begun, or one suspended under us): it
    // wakes again before a cue starts.
    if (!last_pulled_.has_value() || now - *last_pulled_ > kAsleepAfter) {
      waking_ = timing_.wake;
    }
    last_pulled_ = now;
    Prune(now);
    if (waking_ > std::chrono::milliseconds::zero()) {
      waking_ -= std::chrono::milliseconds(ms);
      meter_.Add(0, frames, ms);
      return;
    }
    const double streamed = MixStreams(frame);
    if (playing_.empty() || frame->sample_rate_hz() <= 0) {
      meter_.Add(streamed, frames, ms);
      return;
    }
    const size_t channels = frame->num_channels();
    const double step = static_cast<double>(kRate) / frame->sample_rate_hz();
    int16_t* samples = frame->mutable_data();
    for (Cue& cue : playing_) {
      if (!cue.started.has_value()) {
        cue.started = now;
      }
    }
    double level = 0;
    for (size_t at = 0; at < frames; ++at) {
      double sum = 0;
      for (Cue& cue : playing_) {
        const size_t whole = cue.samples.size();
        if (cue.looped && cue.position >= whole) {
          cue.position -= whole;
        }
        const auto index = static_cast<size_t>(cue.position);
        if (index < whole) {
          const double next =
              index + 1 < whole ? cue.samples[index + 1] : (cue.looped ? cue.samples[0] : 0);
          sum += cue.samples[index] + (cue.position - index) * (next - cue.samples[index]);
        }
        cue.position += step;
      }
      level += (sum / 32768.0) * (sum / 32768.0);
      for (size_t channel = 0; channel < channels; ++channel) {
        int16_t& out = samples[at * channels + channel];
        out = static_cast<int16_t>(std::clamp(out + sum, -32768.0, 32767.0));
      }
    }
    std::erase_if(playing_,
                  [](const Cue& cue) { return !cue.looped && cue.position >= cue.samples.size(); });
    NoteIdle(now);
    meter_.Add(level + streamed, frames, ms);
  }

 private:
  using Clock = std::chrono::steady_clock;
  static constexpr int kRate = 48000;
  // A gap this long in what the device pulls (it pulls every ten milliseconds while it plays)
  // means it stopped taking output, and is woken again before the next cue.
  static constexpr std::chrono::milliseconds kAsleepAfter{200};

  struct Stream {
    uint64_t id;
    void* context;
    bool active;
  };

  bool AnyStreamActive() const {
    return std::any_of(streams_.begin(), streams_.end(),
                       [](const Stream& stream) { return stream.active; });
  }

  // Adds what the active streams give to `frame`, under `mutex_`; answers the sum of the squares
  // of their first channel, for the meter.
  double MixStreams(webrtc::AudioFrame* frame) {
    if (!AnyStreamActive() || frame->sample_rate_hz() <= 0) {
      return 0;
    }
    const size_t frames = frame->samples_per_channel();
    const size_t channels = frame->num_channels();
    pulled_.assign(frames * channels, 0.0f);
    mixed_.assign(frames * channels, 0.0f);
    for (const Stream& stream : streams_) {
      if (!stream.active) {
        continue;
      }
      awr_stream_pull(stream.context, pulled_.data(), frames, channels, frame->sample_rate_hz());
      for (size_t at = 0; at < pulled_.size(); ++at) {
        mixed_[at] += pulled_[at];
      }
    }
    int16_t* samples = frame->mutable_data();
    double level = 0;
    for (size_t at = 0; at < mixed_.size(); ++at) {
      const double value = mixed_[at] * 32768.0;
      if (at % channels == 0) {
        level += mixed_[at] * mixed_[at];
      }
      samples[at] = static_cast<int16_t>(std::clamp(samples[at] + value, -32768.0, 32767.0));
    }
    return level;
  }

  struct Cue {
    uint64_t id;
    int32_t sound;
    std::vector<int16_t> samples;
    bool looped;
    // Where it is, in its own samples.
    double position;
    Clock::time_point given;
    // When its output began, once it has.
    std::optional<Clock::time_point> started;
  };

  // Drops the cues the device never started within the start limit, and those that ran past
  // their length by the end grace without ending; under `mutex_`.
  void Prune(Clock::time_point now) {
    std::erase_if(playing_, [&](const Cue& cue) {
      if (!cue.started.has_value()) {
        return now - cue.given > timing_.start_limit;
      }
      if (cue.looped) {
        return false;
      }
      const auto length = std::chrono::microseconds(
          static_cast<int64_t>(cue.samples.size()) * 1'000'000 / kRate);
      return now - *cue.started > length + timing_.end_grace;
    });
    NoteIdle(now);
  }

  // Marks when the cues fell idle; under `mutex_`.
  void NoteIdle(Clock::time_point now) {
    if (playing_.empty() && !AnyStreamActive() && !idle_since_.has_value()) {
      idle_since_ = now;
    }
  }

  std::mutex mutex_;
  std::vector<Cue> playing_;
  std::vector<Stream> streams_;
  // What a stream gave, and all of them together, reused from pull to pull.
  std::vector<float> pulled_;
  std::vector<float> mixed_;
  uint64_t last_id_ = 0;
  Meter meter_;
  const SpeakerTiming timing_;
  // When the device last pulled output, and how much more it must take before a cue starts.
  std::optional<Clock::time_point> last_pulled_;
  std::chrono::milliseconds waking_{0};
  // Since when no cue has played; unset while one plays, and before the first.
  std::optional<Clock::time_point> idle_since_;
};

// WebRTC's own mixer of what the call receives, with the cues added to its mix. The echo
// canceller's reference is this mix, so whatever the microphone picks up of a cue is taken out
// of what is sent, as it is of the others' voices. A tone factory measures the voices here,
// before the cues are added.
class CueMixer : public webrtc::AudioMixer {
 public:
  CueMixer(std::shared_ptr<Cues> cues, void* played)
      : inner_(webrtc::AudioMixerImpl::Create()),
        cues_(std::move(cues)),
        voices_(played, Meter::kVoicesWindowMs) {}

  bool AddSource(Source* source) override { return inner_->AddSource(source); }
  void RemoveSource(Source* source) override { inner_->RemoveSource(source); }

  void Mix(size_t channels, webrtc::AudioFrame* frame) override {
    inner_->Mix(channels, frame);
    const size_t count = frame->samples_per_channel();
    const int ms = frame->sample_rate_hz() > 0
                       ? static_cast<int>(count * 1000 / frame->sample_rate_hz())
                       : 10;
    double voices = 0;
    if (!frame->muted()) {
      const int16_t* samples = frame->data();
      for (size_t at = 0; at < count; ++at) {
        const double x = samples[at * frame->num_channels()] / 32768.0;
        voices += x * x;
      }
    }
    voices_.Add(voices, count, ms);
    cues_->MixInto(frame);
  }

 private:
  const webrtc::scoped_refptr<webrtc::AudioMixerImpl> inner_;
  const std::shared_ptr<Cues> cues_;
  Meter voices_;
};

// The call's audio device module as WebRTC sees it. The module itself is set up for as long as
// the factory lives, not only while the voice engine is (from a call's first peer connection to
// its last), so its devices can be listed and chosen before a call, and so the cues play through
// it with no call (`PlayForCues`): its playout runs while the call or a cue needs it, and what it
// plays comes from the voice engine while the engine is set up, the cues mixed in (`CueMixer`),
// and otherwise from the cues alone. The devices chosen (`Choose`) hold over the engine's own
// choice of the default. All but the audio callbacks are used on the module's own thread, the
// worker's.
class CallAdm : public webrtc::AudioDeviceModule, private webrtc::AudioTransport {
 public:
  CallAdm(webrtc::scoped_refptr<webrtc::AudioDeviceModule> inner, std::shared_ptr<Cues> cues)
      : inner_(std::move(inner)), cues_(std::move(cues)) {
    set_up_ = inner_->Init() == 0;
    if (!set_up_) {
      RTC_LOG(LS_WARNING) << "the audio device module could not be set up";
      return;
    }
    inner_->RegisterAudioCallback(this);
    inner_->SetPlayoutDevice(0);
    inner_->SetRecordingDevice(0);
  }

  ~CallAdm() override {
    if (set_up_) {
      inner_->StopPlayout();
      inner_->StopRecording();
      inner_->RegisterAudioCallback(nullptr);
      inner_->Terminate();
    }
  }

  // Plays out for the cues while any is given; false where the module cannot play.
  bool PlayForCues() {
    if (!set_up_) {
      return false;
    }
    if (inner_->Playing()) {
      return true;
    }
    return inner_->InitPlayout() == 0 && inner_->StartPlayout() == 0;
  }

  // Stops a playout kept only for the cues once none plays.
  void CuesDone() {
    if (!call_playing_ && inner_->Playing()) {
      inner_->StopPlayout();
    }
  }

  // Records from, or plays out to, device `index` from now on, the call's and the cues' alike;
  // what runs is restarted on it.
  bool Choose(bool recording, uint16_t index) {
    if (recording) {
      chosen_recording_ = index;
    } else {
      chosen_playout_ = index;
    }
    return Switch(recording, index) == 0;
  }

  webrtc::AudioDeviceModule* inner() { return inner_.get(); }

  int32_t Init() override { return set_up_ ? 0 : -1; }
  // The module stays set up until the factory goes.
  int32_t Terminate() override { return 0; }
  bool Initialized() const override { return set_up_; }
  int32_t RegisterAudioCallback(webrtc::AudioTransport* transport) override {
    std::lock_guard<std::mutex> held(transport_mutex_);
    engine_ = transport;
    return 0;
  }

  int32_t InitPlayout() override { return inner_->Playing() ? 0 : inner_->InitPlayout(); }
  int32_t StartPlayout() override {
    call_playing_ = true;
    return inner_->Playing() ? 0 : inner_->StartPlayout();
  }
  int32_t StopPlayout() override {
    call_playing_ = false;
    return cues_->Idle() ? inner_->StopPlayout() : 0;
  }
  bool Playing() const override { return call_playing_; }
  bool PlayoutIsInitialized() const override { return call_playing_ || inner_->PlayoutIsInitialized(); }

  int32_t SetPlayoutDevice(uint16_t index) override {
    return Switch(false, chosen_playout_.value_or(index));
  }
  int32_t SetPlayoutDevice(WindowsDeviceType device) override {
    if (chosen_playout_.has_value()) {
      return Switch(false, *chosen_playout_);
    }
    return inner_->SetPlayoutDevice(device);
  }
  int32_t SetRecordingDevice(uint16_t index) override {
    return Switch(true, chosen_recording_.value_or(index));
  }
  int32_t SetRecordingDevice(WindowsDeviceType device) override {
    if (chosen_recording_.has_value()) {
      return Switch(true, *chosen_recording_);
    }
    return inner_->SetRecordingDevice(device);
  }

  int32_t ActiveAudioLayer(AudioLayer* layer) const override {
    return inner_->ActiveAudioLayer(layer);
  }
  int16_t PlayoutDevices() override { return inner_->PlayoutDevices(); }
  int16_t RecordingDevices() override { return inner_->RecordingDevices(); }
  int32_t PlayoutDeviceName(uint16_t index,
                            char name[webrtc::kAdmMaxDeviceNameSize],
                            char guid[webrtc::kAdmMaxGuidSize]) override {
    return inner_->PlayoutDeviceName(index, name, guid);
  }
  int32_t RecordingDeviceName(uint16_t index,
                              char name[webrtc::kAdmMaxDeviceNameSize],
                              char guid[webrtc::kAdmMaxGuidSize]) override {
    return inner_->RecordingDeviceName(index, name, guid);
  }
  int32_t PlayoutIsAvailable(bool* available) override {
    return inner_->PlayoutIsAvailable(available);
  }
  int32_t RecordingIsAvailable(bool* available) override {
    return inner_->RecordingIsAvailable(available);
  }
  int32_t InitRecording() override { return inner_->InitRecording(); }
  bool RecordingIsInitialized() const override { return inner_->RecordingIsInitialized(); }
  int32_t StartRecording() override { return inner_->StartRecording(); }
  int32_t StopRecording() override { return inner_->StopRecording(); }
  bool Recording() const override { return inner_->Recording(); }
  int32_t InitSpeaker() override { return inner_->InitSpeaker(); }
  bool SpeakerIsInitialized() const override { return inner_->SpeakerIsInitialized(); }
  int32_t InitMicrophone() override { return inner_->InitMicrophone(); }
  bool MicrophoneIsInitialized() const override { return inner_->MicrophoneIsInitialized(); }
  int32_t SpeakerVolumeIsAvailable(bool* available) override {
    return inner_->SpeakerVolumeIsAvailable(available);
  }
  int32_t SetSpeakerVolume(uint32_t volume) override { return inner_->SetSpeakerVolume(volume); }
  int32_t SpeakerVolume(uint32_t* volume) const override { return inner_->SpeakerVolume(volume); }
  int32_t MaxSpeakerVolume(uint32_t* volume) const override {
    return inner_->MaxSpeakerVolume(volume);
  }
  int32_t MinSpeakerVolume(uint32_t* volume) const override {
    return inner_->MinSpeakerVolume(volume);
  }
  int32_t MicrophoneVolumeIsAvailable(bool* available) override {
    return inner_->MicrophoneVolumeIsAvailable(available);
  }
  int32_t SetMicrophoneVolume(uint32_t volume) override {
    return inner_->SetMicrophoneVolume(volume);
  }
  int32_t MicrophoneVolume(uint32_t* volume) const override {
    return inner_->MicrophoneVolume(volume);
  }
  int32_t MaxMicrophoneVolume(uint32_t* volume) const override {
    return inner_->MaxMicrophoneVolume(volume);
  }
  int32_t MinMicrophoneVolume(uint32_t* volume) const override {
    return inner_->MinMicrophoneVolume(volume);
  }
  int32_t SpeakerMuteIsAvailable(bool* available) override {
    return inner_->SpeakerMuteIsAvailable(available);
  }
  int32_t SetSpeakerMute(bool enable) override { return inner_->SetSpeakerMute(enable); }
  int32_t SpeakerMute(bool* enabled) const override { return inner_->SpeakerMute(enabled); }
  int32_t MicrophoneMuteIsAvailable(bool* available) override {
    return inner_->MicrophoneMuteIsAvailable(available);
  }
  int32_t SetMicrophoneMute(bool enable) override { return inner_->SetMicrophoneMute(enable); }
  int32_t MicrophoneMute(bool* enabled) const override { return inner_->MicrophoneMute(enabled); }
  int32_t StereoPlayoutIsAvailable(bool* available) const override {
    return inner_->StereoPlayoutIsAvailable(available);
  }
  int32_t SetStereoPlayout(bool enable) override { return inner_->SetStereoPlayout(enable); }
  int32_t StereoPlayout(bool* enabled) const override { return inner_->StereoPlayout(enabled); }
  int32_t StereoRecordingIsAvailable(bool* available) const override {
    return inner_->StereoRecordingIsAvailable(available);
  }
  int32_t SetStereoRecording(bool enable) override { return inner_->SetStereoRecording(enable); }
  int32_t StereoRecording(bool* enabled) const override {
    return inner_->StereoRecording(enabled);
  }
  int32_t PlayoutDelay(uint16_t* delay_ms) const override {
    return inner_->PlayoutDelay(delay_ms);
  }
  bool BuiltInAECIsAvailable() const override { return inner_->BuiltInAECIsAvailable(); }
  bool BuiltInAGCIsAvailable() const override { return inner_->BuiltInAGCIsAvailable(); }
  bool BuiltInNSIsAvailable() const override { return inner_->BuiltInNSIsAvailable(); }
  int32_t EnableBuiltInAEC(bool enable) override { return inner_->EnableBuiltInAEC(enable); }
  int32_t EnableBuiltInAGC(bool enable) override { return inner_->EnableBuiltInAGC(enable); }
  int32_t EnableBuiltInNS(bool enable) override { return inner_->EnableBuiltInNS(enable); }
  int32_t GetPlayoutUnderrunCount() const override { return inner_->GetPlayoutUnderrunCount(); }
  std::optional<Stats> GetStats() const override { return inner_->GetStats(); }

 private:
  // Sets the device, stopping what runs on the old one first and starting it again on the new,
  // as a device is not changed under a running stream.
  int32_t Switch(bool recording, uint16_t index) {
    if (recording) {
      const bool running = inner_->Recording();
      if (running) {
        inner_->StopRecording();
      }
      const int32_t set = inner_->SetRecordingDevice(index);
      if (running) {
        inner_->InitRecording();
        inner_->StartRecording();
      }
      return set;
    }
    const bool running = inner_->Playing();
    if (running) {
      inner_->StopPlayout();
    }
    const int32_t set = inner_->SetPlayoutDevice(index);
    if (running) {
      inner_->InitPlayout();
      inner_->StartPlayout();
    }
    return set;
  }

  // What the module records goes to the voice engine, and nowhere without one.
  int32_t RecordedDataIsAvailable(const void* samples,
                                  size_t count,
                                  size_t bytes_per_sample,
                                  size_t channels,
                                  uint32_t rate,
                                  uint32_t delay_ms,
                                  int32_t clock_drift,
                                  uint32_t mic_level,
                                  bool key_pressed,
                                  uint32_t& new_mic_level) override {
    return RecordedDataIsAvailable(samples, count, bytes_per_sample, channels, rate, delay_ms,
                                   clock_drift, mic_level, key_pressed, new_mic_level,
                                   std::nullopt);
  }
  int32_t RecordedDataIsAvailable(const void* samples,
                                  size_t count,
                                  size_t bytes_per_sample,
                                  size_t channels,
                                  uint32_t rate,
                                  uint32_t delay_ms,
                                  int32_t clock_drift,
                                  uint32_t mic_level,
                                  bool key_pressed,
                                  uint32_t& new_mic_level,
                                  std::optional<int64_t> capture_time_ns) override {
    std::lock_guard<std::mutex> held(transport_mutex_);
    if (engine_ == nullptr) {
      new_mic_level = mic_level;
      return 0;
    }
    return engine_->RecordedDataIsAvailable(samples, count, bytes_per_sample, channels, rate,
                                            delay_ms, clock_drift, mic_level, key_pressed,
                                            new_mic_level, capture_time_ns);
  }

  // What the module plays comes from the voice engine, whose mix holds the cues; without one,
  // the cues are played alone.
  int32_t NeedMorePlayData(size_t count,
                           size_t bytes_per_sample,
                           size_t channels,
                           uint32_t rate,
                           void* samples,
                           size_t& count_out,
                           int64_t* elapsed_time_ms,
                           int64_t* ntp_time_ms) override {
    std::lock_guard<std::mutex> held(transport_mutex_);
    if (engine_ != nullptr) {
      return engine_->NeedMorePlayData(count, bytes_per_sample, channels, rate, samples,
                                       count_out, elapsed_time_ms, ntp_time_ms);
    }
    alone_.UpdateFrame(0, nullptr, count, static_cast<int>(rate),
                       webrtc::AudioFrame::kNormalSpeech, webrtc::AudioFrame::kVadUnknown,
                       channels);
    cues_->MixInto(&alone_);
    std::memcpy(samples, alone_.data(), count * channels * sizeof(int16_t));
    count_out = count;
    *elapsed_time_ms = -1;
    *ntp_time_ms = -1;
    return 0;
  }

  void PullRenderData(int bits_per_sample,
                      int rate,
                      size_t channels,
                      size_t frames,
                      void* samples,
                      int64_t* elapsed_time_ms,
                      int64_t* ntp_time_ms) override {
    std::lock_guard<std::mutex> held(transport_mutex_);
    if (engine_ != nullptr) {
      engine_->PullRenderData(bits_per_sample, rate, channels, frames, samples, elapsed_time_ms,
                              ntp_time_ms);
    }
  }

  const webrtc::scoped_refptr<webrtc::AudioDeviceModule> inner_;
  const std::shared_ptr<Cues> cues_;
  bool set_up_ = false;
  // Whether the call asked for playout (`StartPlayout`) and has not stopped it since.
  bool call_playing_ = false;
  std::optional<uint16_t> chosen_playout_;
  std::optional<uint16_t> chosen_recording_;
  // The voice engine's callbacks while it is set up, used on the module's audio threads too.
  std::mutex transport_mutex_;
  webrtc::AudioTransport* engine_ = nullptr;
  // The cues alone, played with no voice engine; on the playout thread only.
  webrtc::AudioFrame alone_;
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
  // Whether the audio is a tone's (`AWR_AUDIO_TONE`, or `AWR_AUDIO_ROOM`'s).
  bool tone = false;
  std::unique_ptr<webrtc::Thread> network;
  std::unique_ptr<webrtc::Thread> signaling;
  // The call's audio device module, which the cues keep playing out (`awr_factory_play`).
  webrtc::scoped_refptr<CallAdm> adm;
  // Kept to set the microphone's gain on (`awr_factory_set_input_volume`).
  webrtc::scoped_refptr<webrtc::AudioProcessing> apm;
  std::shared_ptr<Cues> cues;
  // Whether `adm` plays out for the cues, and `cue_alive`, which ends the checks that stop that
  // playout once the factory goes. Both are used on the network thread only.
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
// A picture's width and height, in pixels.
struct Size {
  int width;
  int height;
};

// `width` by `height` scaled down, its aspect kept, to fit within `max_width` by `max_height` (a
// bound of 0 is none), each side rounded to the nearest pixel, which stays within the bound, and
// then down to even, as I420's half-size chroma planes and the encoders take it; as it is where it
// already fits.
Size Within(int width, int height, int max_width, int max_height) {
  const double scale =
      std::min({1.0, max_width > 0 ? static_cast<double>(max_width) / width : 1.0,
                max_height > 0 ? static_cast<double>(max_height) / height : 1.0});
  if (scale >= 1.0) {
    return {width, height};
  }
  const auto side = [scale](int length) {
    return std::max(2, static_cast<int>(std::lround(length * scale)) & ~1);
  };
  return {side(width), side(height)};
}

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

// A camera (`aspen_platform::OpenCamera`), captured while the source lives: the last track of it
// gone, the camera stops and its thread is joined, before the broadcaster it delivers to goes.
class CameraSource : public FrameSource, public webrtc::VideoSinkInterface<webrtc::VideoFrame> {
 public:
  bool Open(const std::string& device, std::string* error) {
    camera_ = aspen_platform::OpenCamera(device, this, error);
    return camera_ != nullptr;
  }
  void OnFrame(const webrtc::VideoFrame& frame) override { Deliver(frame); }

 private:
  std::unique_ptr<aspen_platform::Camera> camera_;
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
    const Size fitted = Within(buffer->width(), buffer->height(), max_width_, max_height_);
    if (fitted.width != buffer->width() || fitted.height != buffer->height()) {
      auto scaled = webrtc::I420Buffer::Create(fitted.width, fitted.height);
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
// A captured screen's frames as they are sent: I420, scaled down within `AWR_SCREEN_MAX_WIDTH` by
// `AWR_SCREEN_MAX_HEIGHT`, as the TypeScript client's `SCREEN_QUALITY` bounds a browser's capture,
// so a screen larger than 4K (a 5K display, a wide one) is sent at the most the bound holds of its
// own shape rather than at a size viewers' decoders and bandwidth were never asked to carry.
class ScreenFrames {
 public:
  webrtc::scoped_refptr<webrtc::I420Buffer> Convert(const webrtc::DesktopFrame& frame) {
    const int width = frame.size().width();
    const int height = frame.size().height();
    const Size sent = Within(width, height, AWR_SCREEN_MAX_WIDTH, AWR_SCREEN_MAX_HEIGHT);
    const bool scaled = sent.width != width || sent.height != height;
    // A frame that is scaled is converted whole first, into a buffer kept between frames, which
    // are mostly of one size; the buffer sent is always new, since the encoder holds it.
    if (scaled && (full_ == nullptr || full_->width() != width || full_->height() != height)) {
      full_ = webrtc::I420Buffer::Create(width, height);
    }
    webrtc::scoped_refptr<webrtc::I420Buffer> converted =
        scaled ? full_ : webrtc::I420Buffer::Create(width, height);
    libyuv::ARGBToI420(frame.data(), frame.stride(), converted->MutableDataY(),
                       converted->StrideY(), converted->MutableDataU(), converted->StrideU(),
                       converted->MutableDataV(), converted->StrideV(), width, height);
    if (!scaled) {
      return converted;
    }
    auto sent_buffer = webrtc::I420Buffer::Create(sent.width, sent.height);
    sent_buffer->ScaleFrom(*converted);
    return sent_buffer;
  }

 private:
  webrtc::scoped_refptr<webrtc::I420Buffer> full_;
};

// A screen, or a window, the user picks in the system's own picker (`aspen_platform::OpenScreen`),
// captured on a thread of its own up to `AWR_SCREEN_FPS` while the source lives. What becomes of
// the share is told to `events` (`awr_share_state`), and `awr_share_done` lets Rust free `events`
// once the thread is joined.
class ScreenSource : public FrameSource, public webrtc::DesktopCapturer::Callback {
 public:
  // `open` makes the capture on the share's own thread, which uses and destroys it there.
  using Open = std::function<std::unique_ptr<aspen_platform::Screen>()>;

  ScreenSource(Open open, void* events)
      : FrameSource(/*screencast=*/true), open_(std::move(open)), events_(events) {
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
    std::unique_ptr<aspen_platform::Screen> screen = open_();
    if (screen == nullptr) {
      Tell(AWR_SHARE_ENDED);
      return;
    }
    screen->Start(this);
    const auto period = std::chrono::microseconds(1'000'000 / AWR_SCREEN_FPS);
    auto next = std::chrono::steady_clock::now();
    while (!stop_ && !ended_) {
      screen->CaptureFrame();
      next += period;
      std::this_thread::sleep_until(next);
    }
    if (ended_) {
      Tell(!started_ && screen->Declined() ? AWR_SHARE_DECLINED : AWR_SHARE_ENDED);
    }
  }

  void Show(const webrtc::DesktopFrame& frame) {
    const int width = frame.size().width();
    const int height = frame.size().height();
    if (width <= 0 || height <= 0) {
      return;
    }
    Deliver(webrtc::VideoFrame::Builder()
                .set_video_frame_buffer(frames_.Convert(frame))
                .set_timestamp_us(webrtc::TimeMicros())
                .set_rotation(webrtc::kVideoRotation_0)
                .build());
    if (!started_) {
      started_ = true;
      Tell(AWR_SHARE_STARTED);
    }
  }

  void Tell(int32_t state) { awr_share_state(events_, state); }

  const Open open_;
  void* const events_;
  std::atomic<bool> stop_{false};
  // Only the capture thread reads and writes these.
  ScreenFrames frames_;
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

// No codecs, in place of the library's where a factory offers H.264 alone
// (`AWR_VIDEO_H264_ALONE`).
class NoEncoders : public webrtc::VideoEncoderFactory {
 public:
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override { return {}; }
  std::unique_ptr<webrtc::VideoEncoder> Create(const webrtc::Environment& /*env*/,
                                               const webrtc::SdpVideoFormat& /*format*/) override {
    return nullptr;
  }
};

class NoDecoders : public webrtc::VideoDecoderFactory {
 public:
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override { return {}; }
  std::unique_ptr<webrtc::VideoDecoder> Create(const webrtc::Environment& /*env*/,
                                               const webrtc::SdpVideoFormat& /*format*/) override {
    return nullptr;
  }
};
}  // namespace

struct AwrSink {
  webrtc::scoped_refptr<webrtc::VideoTrackInterface> track;
  std::unique_ptr<FrameSink> sink;
};

extern "C" {

AwrFactory* awr_factory_create(int32_t audio,
                               double tone_hz,
                               void* played,
                               void* cues_played,
                               AwrSpeaker speaker,
                               void* h264,
                               int32_t video) {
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
  made->tone = audio == AWR_AUDIO_TONE || audio == AWR_AUDIO_ROOM;
  const std::shared_ptr<Room> room = audio == AWR_AUDIO_ROOM ? std::make_shared<Room>() : nullptr;
  made->network = webrtc::Thread::CreateWithSocketServer();
  made->network->SetName("aspen-webrtc-network", nullptr);
  made->signaling = webrtc::Thread::Create();
  made->signaling->SetName("aspen-webrtc-signaling", nullptr);
  if (!made->network->Start() || !made->signaling->Start()) {
    return nullptr;
  }
  webrtc::Environment env = webrtc::CreateEnvironment();
  made->cues = std::make_shared<Cues>(
      cues_played, SpeakerTiming{std::chrono::milliseconds(speaker.wake_ms),
                                 std::chrono::milliseconds(speaker.keep_awake_ms),
                                 std::chrono::milliseconds(speaker.start_limit_ms),
                                 std::chrono::milliseconds(speaker.end_grace_ms)});
  // The audio device module is made on the thread that drives it, the worker's, which is the
  // network thread.
  made->adm = made->network->BlockingCall([&]() -> webrtc::scoped_refptr<CallAdm> {
    made->cue_alive = webrtc::PendingTaskSafetyFlag::Create();
    webrtc::scoped_refptr<webrtc::AudioDeviceModule> inner =
        made->tone ? webrtc::TestAudioDeviceModule::Create(
                         env, std::make_unique<ToneCapturer>(tone_hz, room),
                         std::make_unique<Speaker>(room))
                   : webrtc::CreateAudioDeviceModule(
                         env, webrtc::AudioDeviceModule::kPlatformDefaultAudio);
    if (inner == nullptr) {
      return nullptr;
    }
    return webrtc::make_ref_counted<CallAdm>(std::move(inner), made->cues);
  });
  if (made->adm == nullptr) {
    return nullptr;
  }
  webrtc::PeerConnectionFactoryDependencies deps;
  deps.network_thread = made->network.get();
  deps.signaling_thread = made->signaling.get();
  deps.env = env;
  deps.adm = made->adm;
  deps.audio_mixer = webrtc::make_ref_counted<CueMixer>(made->cues, played);
  deps.audio_encoder_factory = webrtc::CreateBuiltinAudioEncoderFactory();
  deps.audio_decoder_factory = webrtc::CreateBuiltinAudioDecoderFactory();
  made->apm = webrtc::BuiltinAudioProcessingBuilder().Build(env);
  if (made->apm == nullptr) {
    return nullptr;
  }
  deps.audio_processing_builder = webrtc::CustomAudioProcessing(made->apm);
  std::unique_ptr<webrtc::VideoEncoderFactory> library_encoders =
      video == AWR_VIDEO_H264_ALONE
          ? std::unique_ptr<webrtc::VideoEncoderFactory>(std::make_unique<NoEncoders>())
          : std::make_unique<webrtc::VideoEncoderFactoryTemplate<
                webrtc::LibvpxVp8EncoderTemplateAdapter, webrtc::LibvpxVp9EncoderTemplateAdapter,
                webrtc::LibaomAv1EncoderTemplateAdapter>>();
  std::unique_ptr<webrtc::VideoDecoderFactory> library_decoders =
      video == AWR_VIDEO_H264_ALONE
          ? std::unique_ptr<webrtc::VideoDecoderFactory>(std::make_unique<NoDecoders>())
          : std::make_unique<webrtc::VideoDecoderFactoryTemplate<
                webrtc::LibvpxVp8DecoderTemplateAdapter, webrtc::LibvpxVp9DecoderTemplateAdapter,
                webrtc::Dav1dDecoderTemplateAdapter>>();
  deps.video_encoder_factory = aspen_platform::VideoEncoders(std::move(library_encoders), h264);
  deps.video_decoder_factory = aspen_platform::VideoDecoders(std::move(library_decoders), h264);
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
  // The module is released on its own thread, as it was made.
  factory->network->BlockingCall([&] {
    factory->cue_alive->SetNotAlive();
    if (factory->cue_playout) {
      factory->adm->CuesDone();
    }
    factory->adm = nullptr;
  });
  delete factory;
}

namespace {

// Stops the playout kept for the cues once none has played for the speaker's `keep_awake`, so
// the device stays awake, playing silence, for the sounds that follow one soon after; checks
// again a quarter second later until then.
void StopCuesWhenDone(AwrFactory* factory) {
  if (factory->cues->AsleepEnough()) {
    factory->adm->CuesDone();
    factory->cue_playout = false;
    return;
  }
  factory->network->PostDelayedTask(
      webrtc::SafeTask(factory->cue_alive, [factory] { StopCuesWhenDone(factory); }),
      webrtc::TimeDelta::Millis(250));
}

}  // namespace

uint64_t awr_factory_play(AwrFactory* factory,
                          int32_t sound,
                          const int16_t* samples,
                          size_t count,
                          int32_t looped) {
  return factory->network->BlockingCall([&]() -> uint64_t {
    const uint64_t id =
        factory->cues->Add(sound, std::vector<int16_t>(samples, samples + count), looped != 0);
    if (id == 0) {
      return 0;
    }
    // Asked each time, not only when the cues' playout is not yet kept: the call may have
    // stopped it under a playout kept for the cues once they fell idle.
    if (!factory->adm->PlayForCues()) {
      RTC_LOG(LS_WARNING) << "the call's cues could not start playing";
      factory->cues->Stop(id);
      return 0;
    }
    if (!factory->cue_playout) {
      factory->cue_playout = true;
      StopCuesWhenDone(factory);
    }
    return id;
  });
}

void awr_factory_stop_playing(AwrFactory* factory, uint64_t id) {
  factory->cues->Stop(id);
}

uint64_t awr_factory_add_stream(AwrFactory* factory, void* context) {
  return factory->cues->AddStream(context);
}

int32_t awr_factory_stream_active(AwrFactory* factory, uint64_t stream, int32_t active) {
  if (active == 0) {
    factory->cues->SetStreamActive(stream, false);
    return 1;
  }
  return factory->network->BlockingCall([&]() -> int32_t {
    factory->cues->SetStreamActive(stream, true);
    // Asked each time, as for a cue: the call may have stopped a playout kept for the cues.
    if (!factory->adm->PlayForCues()) {
      RTC_LOG(LS_WARNING) << "a media stream could not start playing";
      factory->cues->SetStreamActive(stream, false);
      return 0;
    }
    if (!factory->cue_playout) {
      factory->cue_playout = true;
      StopCuesWhenDone(factory);
    }
    return 1;
  });
}

void awr_factory_remove_stream(AwrFactory* factory, uint64_t stream) {
  factory->cues->RemoveStream(stream);
}

int32_t awr_factory_playout_delay_ms(AwrFactory* factory) {
  return factory->network->BlockingCall([&]() -> int32_t {
    uint16_t delay = 0;
    return factory->adm->PlayoutDelay(&delay) == 0 ? delay : -1;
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
    auto* adm = factory->adm->inner();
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
    const uint16_t device = index < 0 ? 0 : static_cast<uint16_t>(index);
    return factory->adm->Choose(recording != 0, device) ? 1 : 0;
  });
}

int32_t awr_factory_recording(AwrFactory* factory) {
  return factory->network->BlockingCall([&] { return factory->adm->inner()->Recording() ? 1 : 0; });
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
  return aspen_platform::ListCameras(out) ? 1 : 0;
}

AwrTrack* awr_factory_camera(AwrFactory* factory, AwrStr id, AwrStr device, void* error) {
  auto source = webrtc::make_ref_counted<CameraSource>();
  std::string why;
  if (!source->Open(text(device), &why)) {
    set(error, why);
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

int32_t awr_screen_picker_available(void) {
  return aspen_platform::ScreenPickerAvailable() ? 1 : 0;
}

void awr_screen_sent_size(int32_t width,
                          int32_t height,
                          int32_t* sent_width,
                          int32_t* sent_height) {
  const webrtc::BasicDesktopFrame frame(webrtc::DesktopSize(width, height));
  const auto sent = ScreenFrames().Convert(frame);
  *sent_width = sent->width();
  *sent_height = sent->height();
}

int32_t awr_own_picker_available(void) {
  return aspen_platform::OwnPickerAvailable() ? 1 : 0;
}

int32_t awr_list_sources(void* out) {
  return aspen_platform::ListSources(out) ? 1 : 0;
}

AwrTrack* awr_factory_screen(AwrFactory* factory,
                             AwrStr id,
                             int32_t choice,
                             int64_t source_id,
                             int32_t motion,
                             void* events) {
  webrtc::scoped_refptr<FrameSource> source;
  switch (choice) {
    case AWR_SCREEN_SYSTEM:
      source = webrtc::make_ref_counted<ScreenSource>(
          [] { return aspen_platform::OpenScreen(AWR_SCREEN_FPS); }, events);
      break;
    case AWR_SCREEN_PATTERN:
      source = webrtc::make_ref_counted<ScreenPatternSource>(events);
      break;
    case AWR_SCREEN_DISPLAY:
    case AWR_SCREEN_WINDOW: {
      const bool window = choice == AWR_SCREEN_WINDOW;
      source = webrtc::make_ref_counted<ScreenSource>(
          [window, source_id] {
            return aspen_platform::OpenSource(window, source_id, AWR_SCREEN_FPS);
          },
          events);
      break;
    }
    default:
      // A choice this shim does not know opens nothing; `events` is still told it is done with.
      awr_share_done(events);
      return nullptr;
  }
  factory->signaling->BlockingCall(
      [&] { source->SetState(webrtc::MediaSourceInterface::kLive); });
  auto track = factory->factory->CreateVideoTrack(source, text(id));
  if (track == nullptr) {
    return nullptr;
  }
  if (motion != 0) {
    // A sender reads the hint over the source's `is_screencast`, and keeps the frame rate of
    // a fluid track (`WebRtcVideoSendStream::GetDegradationPreference`).
    track->set_content_hint(webrtc::VideoTrackInterface::ContentHint::kFluid);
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

namespace {

// H.273's matrix coefficients as `awr_decoded` names them: 1 BT.709, 6 BT.601, 9 BT.2020, and -1
// where the stream does not say or says another.
int32_t matrix_of(const std::optional<webrtc::ColorSpace>& color) {
  if (!color.has_value()) {
    return -1;
  }
  switch (color->matrix()) {
    case webrtc::ColorSpace::MatrixID::kBT709:
      return 1;
    case webrtc::ColorSpace::MatrixID::kBT470BG:
    case webrtc::ColorSpace::MatrixID::kSMPTE170M:
      return 6;
    case webrtc::ColorSpace::MatrixID::kBT2020_NCL:
    case webrtc::ColorSpace::MatrixID::kBT2020_CL:
      return 9;
    case webrtc::ColorSpace::MatrixID::kRGB:
    case webrtc::ColorSpace::MatrixID::kUnspecified:
    case webrtc::ColorSpace::MatrixID::kFCC:
    case webrtc::ColorSpace::MatrixID::kSMPTE240M:
    case webrtc::ColorSpace::MatrixID::kYCOCG:
    case webrtc::ColorSpace::MatrixID::kSMPTE2085:
    case webrtc::ColorSpace::MatrixID::kCDNCLS:
    case webrtc::ColorSpace::MatrixID::kCDCLS:
    case webrtc::ColorSpace::MatrixID::kBT2100_ICTCP:
      return -1;
  }
  return -1;
}

// Hands each picture a decoder gives to Rust, stamped with the timestamp its packet was given.
class DecodedToRust : public webrtc::DecodedImageCallback {
 public:
  // Where the pictures of the packet being decoded go; set only while it is.
  void* context = nullptr;
  // Each packet's RTP timestamp, which the decoder carries to its pictures, and its own.
  std::deque<std::pair<uint32_t, int64_t>> stamps;

  int32_t Decoded(webrtc::VideoFrame& frame) override {
    int64_t pts = 0;
    for (const auto& [rtp, stamp] : stamps) {
      if (rtp == frame.rtp_timestamp()) {
        pts = stamp;
      }
    }
    const auto buffer = frame.video_frame_buffer()->ToI420();
    if (buffer == nullptr || context == nullptr) {
      return 0;
    }
    const auto& color = frame.color_space();
    const bool full = color.has_value() && color->range() == webrtc::ColorSpace::RangeID::kFull;
    awr_decoded(context, pts, buffer->width(), buffer->height(), buffer->DataY(),
                buffer->StrideY(), buffer->DataU(), buffer->StrideU(), buffer->DataV(),
                buffer->StrideV(), matrix_of(color), full ? 1 : 0);
    return 0;
  }
};

}  // namespace

struct AwrDecoder {
  std::unique_ptr<webrtc::VideoDecoder> decoder;
  DecodedToRust callback;
  uint32_t next_rtp = 0;
};

AwrDecoder* awr_decoder_create(int32_t codec) {
  const webrtc::Environment env = webrtc::CreateEnvironment();
  std::unique_ptr<webrtc::VideoDecoder> decoder;
  webrtc::VideoCodecType type;
  switch (codec) {
    case AWR_CODEC_VP8:
      decoder = webrtc::CreateVp8Decoder(env);
      type = webrtc::kVideoCodecVP8;
      break;
    case AWR_CODEC_VP9:
      decoder = webrtc::VP9Decoder::Create();
      type = webrtc::kVideoCodecVP9;
      break;
    case AWR_CODEC_AV1:
      decoder = webrtc::CreateDav1dDecoder(env);
      type = webrtc::kVideoCodecAV1;
      break;
    default:
      return nullptr;
  }
  if (decoder == nullptr) {
    return nullptr;
  }
  webrtc::VideoDecoder::Settings settings;
  settings.set_codec_type(type);
  settings.set_number_of_cores(static_cast<int>(std::max(1u, std::thread::hardware_concurrency())));
  if (!decoder->Configure(settings)) {
    return nullptr;
  }
  auto made = std::make_unique<AwrDecoder>();
  made->decoder = std::move(decoder);
  made->decoder->RegisterDecodeCompleteCallback(&made->callback);
  return made.release();
}

int32_t awr_decoder_decode(AwrDecoder* decoder,
                           const uint8_t* data,
                           size_t len,
                           int64_t pts,
                           int32_t key,
                           void* context) {
  // A packet's pictures come out within its decode, with the stamps of packets not long before.
  constexpr size_t kStampsKept = 64;
  webrtc::EncodedImage image;
  image.SetEncodedData(webrtc::EncodedImageBuffer::Create(data, len));
  const uint32_t rtp = ++decoder->next_rtp;
  image.SetRtpTimestamp(rtp);
  image.SetFrameType(key != 0 ? webrtc::VideoFrameType::kVideoFrameKey
                              : webrtc::VideoFrameType::kVideoFrameDelta);
  decoder->callback.stamps.emplace_back(rtp, pts);
  while (decoder->callback.stamps.size() > kStampsKept) {
    decoder->callback.stamps.pop_front();
  }
  decoder->callback.context = context;
  const int32_t result = decoder->decoder->Decode(image, /*render_time_ms=*/0);
  decoder->callback.context = nullptr;
  return result == WEBRTC_VIDEO_CODEC_OK || result == WEBRTC_VIDEO_CODEC_NO_OUTPUT ? 1 : 0;
}

void awr_decoder_destroy(AwrDecoder* decoder) {
  if (decoder != nullptr) {
    decoder->decoder->Release();
  }
  delete decoder;
}
