// The shim's macOS parts (`platform.h`): cameras through AVFoundation (WebRTC's Objective-C SDK's
// capturer), shared screens through ScreenCaptureKit's own picker (WebRTC's capturer) or, for the
// app's own picker, WebRTC's capturers that need no ScreenCaptureKit, and H.264 through
// VideoToolbox (the SDK's encoder and decoder) beside WebRTC's own codecs. Compiled with automatic
// reference counting.

#include "platform.h"

#import <AVFoundation/AVFoundation.h>
#import <AppKit/AppKit.h>
#import <CoreMedia/CoreMedia.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <dispatch/dispatch.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

#import "components/capturer/RTCCameraVideoCapturer.h"
#import "components/video_codec/RTCVideoDecoderFactoryH264.h"
#import "components/video_codec/RTCVideoEncoderFactoryH264.h"
#include "api/make_ref_counted.h"
#include "api/video_codecs/h264_profile_level_id.h"
#include "media/base/media_constants.h"
#include "api/video/video_rotation.h"
#include "libyuv/planar_functions.h"
#include "libyuv/scale_argb.h"
#include "modules/desktop_capture/desktop_capture_options.h"
#include "modules/desktop_capture/mac/screen_capturer_sck.h"
#include "rtc_base/time_utils.h"
#import "sdk/objc/base/RTCVideoFrame.h"
#import "sdk/objc/native/api/video_decoder_factory.h"
#import "sdk/objc/native/api/video_encoder_factory.h"
#include "sdk/objc/native/src/objc_frame_buffer.h"
#include "shim.h"

// Hands each frame the SDK's camera capturer gives to the sink it was made with, until detached;
// frames come on the capture session's queue, so detaching waits out one being handed over.
@interface AspenCameraFrames : NSObject <RTC_OBJC_TYPE (RTCVideoCapturerDelegate)>
- (instancetype)initWithSink:(webrtc::VideoSinkInterface<webrtc::VideoFrame>*)sink;
- (void)detach;
@end

@implementation AspenCameraFrames {
  std::mutex _lock;
  webrtc::VideoSinkInterface<webrtc::VideoFrame>* _sink;
}

- (instancetype)initWithSink:(webrtc::VideoSinkInterface<webrtc::VideoFrame>*)sink {
  self = [super init];
  if (self) {
    _sink = sink;
  }
  return self;
}

- (void)detach {
  std::lock_guard<std::mutex> held(_lock);
  _sink = nullptr;
}

- (void)capturer:(RTC_OBJC_TYPE(RTCVideoCapturer) *)capturer
    didCaptureVideoFrame:(RTC_OBJC_TYPE(RTCVideoFrame) *)frame {
  std::lock_guard<std::mutex> held(_lock);
  if (_sink == nullptr) {
    return;
  }
  // Stamped on WebRTC's clock as it arrives, as the Linux module's frames and the pattern's are;
  // the capture's own stamp is the host clock's.
  _sink->OnFrame(webrtc::VideoFrame::Builder()
                     .set_video_frame_buffer(webrtc::make_ref_counted<webrtc::ObjCFrameBuffer>(
                         frame.buffer))
                     .set_timestamp_us(webrtc::TimeMicros())
                     .set_rotation(static_cast<webrtc::VideoRotation>(frame.rotation))
                     .build());
}
@end

// Whether the user closed ScreenCaptureKit's picker without picking, which the picker tells its
// observers alone. It names no stream for the first picker a capturer opens, so a cancel is taken
// for a screen's only where that screen is the one open (`open_screens`); the app shares one
// screen at a time.
API_AVAILABLE(macos(14.0))
@interface AspenPickerWatch : NSObject <SCContentSharingPickerObserver>
@property(atomic) BOOL cancelled;
@end

namespace {
// The screens open, by which a picker's cancel is known to be a screen's.
std::atomic<int> open_screens{0};
}  // namespace

@implementation AspenPickerWatch
- (void)contentSharingPicker:(SCContentSharingPicker*)picker
          didCancelForStream:(SCStream*)stream {
  if (open_screens.load() == 1) {
    self.cancelled = YES;
  }
}

- (void)contentSharingPicker:(SCContentSharingPicker*)picker
         didUpdateWithFilter:(SCContentFilter*)filter
                   forStream:(SCStream*)stream {
}

- (void)contentSharingPickerStartDidFailWithError:(NSError*)error {
}
@end

namespace aspen_platform {
namespace {

// How long a camera may take to start or stop before it is given up on.
constexpr int64_t kCameraWait = 10 * NSEC_PER_SEC;

// The cameras macOS lists that a call may send: built in, connected, and on macOS 14 and later an
// iPhone's Continuity Camera, as Chromium lists them.
NSArray<AVCaptureDevice*>* Cameras() {
  NSArray<AVCaptureDeviceType>* types;
  if (@available(macOS 14.0, *)) {
    types = @[
      AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal,
      AVCaptureDeviceTypeContinuityCamera
    ];
  } else {
    types = @[ AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternalUnknown ];
  }
  return [AVCaptureDeviceDiscoverySession
             discoverySessionWithDeviceTypes:types
                                   mediaType:AVMediaTypeVideo
                                    position:AVCaptureDevicePositionUnspecified]
      .devices;
}

// The format of `device` nearest `AWR_CAMERA_WIDTH` by `AWR_CAMERA_HEIGHT` in area, the larger
// where two are as near, and the frame rate to ask of it: `AWR_CAMERA_FPS`, or the nearest the
// format allows.
AVCaptureDeviceFormat* NearestFormat(AVCaptureDevice* device, NSInteger* fps) {
  const double wanted =
      static_cast<double>(AWR_CAMERA_WIDTH) * static_cast<double>(AWR_CAMERA_HEIGHT);
  AVCaptureDeviceFormat* nearest = nil;
  double nearest_distance = 0;
  double nearest_area = 0;
  for (AVCaptureDeviceFormat* format in
       [RTC_OBJC_TYPE(RTCCameraVideoCapturer) supportedFormatsForDevice:device]) {
    const CMVideoDimensions size = CMVideoFormatDescriptionGetDimensions(format.formatDescription);
    const double area = static_cast<double>(size.width) * size.height;
    const double distance = std::fabs(area - wanted);
    if (nearest == nil || distance < nearest_distance ||
        (distance == nearest_distance && area > nearest_area)) {
      nearest = format;
      nearest_distance = distance;
      nearest_area = area;
    }
  }
  if (nearest == nil) {
    return nil;
  }
  const double target = static_cast<double>(AWR_CAMERA_FPS);
  double best = 0;
  for (AVFrameRateRange* range in nearest.videoSupportedFrameRateRanges) {
    const double allowed = std::clamp(target, range.minFrameRate, range.maxFrameRate);
    if (best == 0 || std::fabs(allowed - target) < std::fabs(best - target)) {
      best = allowed;
    }
  }
  *fps = std::max<NSInteger>(1, static_cast<NSInteger>(std::lround(best)));
  return nearest;
}

class SdkCamera : public Camera {
 public:
  SdkCamera(RTC_OBJC_TYPE(RTCCameraVideoCapturer) * capturer, AspenCameraFrames* frames)
      : capturer_(capturer), frames_(frames) {}
  ~SdkCamera() override {
    dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
    [capturer_ stopCaptureWithCompletionHandler:^{
      dispatch_semaphore_signal(stopped);
    }];
    dispatch_semaphore_wait(stopped, dispatch_time(DISPATCH_TIME_NOW, kCameraWait));
    [frames_ detach];
  }

 private:
  RTC_OBJC_TYPE(RTCCameraVideoCapturer) * capturer_;
  AspenCameraFrames* frames_;
};

// ScreenCaptureKit's capturer of what the user picks in `SCContentSharingPicker`, which WebRTC
// opens on macOS 14.0 and later, the version the picker first came in: its
// `GenericCapturerSckWithPickerAvailable` and `CreateGenericCapturerSck` check
// `@available(macOS 14.0, *)` (`modules/desktop_capture/mac/screen_capturer_sck.mm`), and a
// macOS before it has no way to share a screen here (`ScreenPickerAvailable`).
class API_AVAILABLE(macos(14.0)) PickerScreen : public Screen {
 public:
  PickerScreen(std::unique_ptr<webrtc::DesktopCapturer> capturer, AspenPickerWatch* watch)
      : capturer_(std::move(capturer)), watch_(watch) {
    ++open_screens;
    [SCContentSharingPicker.sharedPicker addObserver:watch_];
  }
  ~PickerScreen() override {
    capturer_.reset();
    [SCContentSharingPicker.sharedPicker removeObserver:watch_];
    --open_screens;
  }
  void Start(webrtc::DesktopCapturer::Callback* callback) override { capturer_->Start(callback); }
  void CaptureFrame() override { capturer_->CaptureFrame(); }
  bool Declined() const override { return watch_.cancelled; }

 private:
  std::unique_ptr<webrtc::DesktopCapturer> capturer_;
  AspenPickerWatch* const watch_;
};

// Handles what waits on this thread's run loop. A screen capturer's display streams deliver each
// frame and what changed in it through sources on the run loop of the thread that started it,
// which nothing else turns on the share's thread.
void TurnRunLoop() {
  while (CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0, true) == kCFRunLoopRunHandledSource) {
  }
}

// A capture of a screen or window picked in the app's own picker, through WebRTC's capturers that
// need no ScreenCaptureKit (`SourceCapturer`), which macOS 12 and 13, without ScreenCaptureKit's
// picker, share through.
class SourceScreen : public Screen {
 public:
  explicit SourceScreen(std::unique_ptr<webrtc::DesktopCapturer> capturer)
      : capturer_(std::move(capturer)) {}
  void Start(webrtc::DesktopCapturer::Callback* callback) override { capturer_->Start(callback); }
  void CaptureFrame() override {
    TurnRunLoop();
    capturer_->CaptureFrame();
  }
  bool Declined() const override { return false; }

 private:
  std::unique_ptr<webrtc::DesktopCapturer> capturer_;
};

// A capturer of screens (`ScreenCapturerMac`) or, where `window` is set, of windows
// (`WindowCapturerMac`, over CGWindowListCreateImage): WebRTC's own, with ScreenCaptureKit turned
// off, so it opens no picker and runs on every macOS the app does. A screen is read from its
// display stream's surfaces where `streamed` is set, which is cheap for every frame of a share
// but has nothing until the stream's first frame arrives (`TurnRunLoop`), and otherwise read whole
// by CGDisplayCreateImage on each capture, which a single thumbnail wants. Null where WebRTC made
// none.
std::unique_ptr<webrtc::DesktopCapturer> SourceCapturer(bool window, bool streamed) {
  webrtc::DesktopCaptureOptions options = webrtc::DesktopCaptureOptions::CreateDefault();
  options.set_allow_sck_capturer(false);
  options.set_allow_iosurface(streamed);
  return window ? webrtc::DesktopCapturer::CreateWindowCapturer(options)
                : webrtc::DesktopCapturer::CreateScreenCapturer(options);
}

// Keeps the last frame a capturer gave.
class Taken : public webrtc::DesktopCapturer::Callback {
 public:
  void OnCaptureResult(webrtc::DesktopCapturer::Result result,
                       std::unique_ptr<webrtc::DesktopFrame> frame) override {
    result_ = result;
    frame_ = std::move(frame);
  }

  webrtc::DesktopCapturer::Result result_ = webrtc::DesktopCapturer::Result::ERROR_TEMPORARY;
  std::unique_ptr<webrtc::DesktopFrame> frame_;
};

// How often, and how far apart, a thumbnail's capture is tried while the capturer answers that it
// could not take one this time (`ERROR_TEMPORARY`, a window whose picture macOS did not give);
// few, since each source listed may wait this long.
constexpr int kThumbnailTries = 3;
constexpr std::chrono::milliseconds kThumbnailWait{50};

// A frame of the source `capturer` has selected, or null where none came.
std::unique_ptr<webrtc::DesktopFrame> Capture(webrtc::DesktopCapturer& capturer, Taken& taken) {
  for (int tried = 0; tried < kThumbnailTries; ++tried) {
    taken.frame_.reset();
    capturer.CaptureFrame();
    switch (taken.result_) {
      case webrtc::DesktopCapturer::Result::SUCCESS:
        if (taken.frame_ != nullptr) {
          return std::move(taken.frame_);
        }
        break;
      case webrtc::DesktopCapturer::Result::ERROR_TEMPORARY:
        break;
      case webrtc::DesktopCapturer::Result::ERROR_PERMANENT:
        return nullptr;
    }
    std::this_thread::sleep_for(kThumbnailWait);
  }
  return nullptr;
}

// `frame` scaled to fit within `AWR_THUMBNAIL_WIDTH` by `AWR_THUMBNAIL_HEIGHT`, its aspect kept,
// into `pixels`, made opaque: the capturers' pixels are premultiplied, so dropping their alpha
// shows them over black, as the picker's tiles are.
AwrPicture Thumbnail(const webrtc::DesktopFrame& frame, std::vector<uint8_t>* pixels) {
  const int width = frame.size().width();
  const int height = frame.size().height();
  const double scale = std::min({static_cast<double>(AWR_THUMBNAIL_WIDTH) / width,
                                 static_cast<double>(AWR_THUMBNAIL_HEIGHT) / height, 1.0});
  const int scaled_width = std::max(1, static_cast<int>(std::lround(width * scale)));
  const int scaled_height = std::max(1, static_cast<int>(std::lround(height * scale)));
  pixels->assign(static_cast<size_t>(scaled_width) * scaled_height * 4, 0);
  libyuv::ARGBScale(frame.data(), frame.stride(), width, height, pixels->data(), scaled_width * 4,
                    scaled_width, scaled_height, libyuv::kFilterBox);
  for (size_t alpha = 3; alpha < pixels->size(); alpha += 4) {
    (*pixels)[alpha] = 0xff;
  }
  return AwrPicture{pixels->data(), scaled_width, scaled_height};
}

// The icon of the application owning `window`, `AWR_ICON_SIZE` pixels square, into `pixels`;
// false where its owner is no application with an icon. Reading a window's owner needs no
// permission.
bool WindowIcon(webrtc::DesktopCapturer::SourceId window, std::vector<uint8_t>* pixels) {
  @autoreleasepool {
    NSArray* windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionIncludingWindow, static_cast<CGWindowID>(window)));
    NSDictionary* info = windows.firstObject;
    NSNumber* owner = info[(__bridge NSString*)kCGWindowOwnerPID];
    if (owner == nil) {
      return false;
    }
    NSImage* icon =
        [NSRunningApplication runningApplicationWithProcessIdentifier:owner.intValue].icon;
    if (icon == nil) {
      return false;
    }
    pixels->assign(static_cast<size_t>(AWR_ICON_SIZE) * AWR_ICON_SIZE * 4, 0);
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    // BGRA in memory, premultiplied, as Core Graphics draws.
    CGContextRef context = CGBitmapContextCreate(
        pixels->data(), AWR_ICON_SIZE, AWR_ICON_SIZE, 8, AWR_ICON_SIZE * 4, space,
        static_cast<CGBitmapInfo>(kCGImageAlphaPremultipliedFirst) | kCGBitmapByteOrder32Little);
    CGColorSpaceRelease(space);
    if (context == nullptr) {
      return false;
    }
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext = [NSGraphicsContext graphicsContextWithCGContext:context
                                                                               flipped:NO];
    [icon drawInRect:NSMakeRect(0, 0, AWR_ICON_SIZE, AWR_ICON_SIZE)
            fromRect:NSZeroRect
           operation:NSCompositingOperationCopy
            fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];
    CGContextRelease(context);
    // The app draws pictures with straight alpha.
    libyuv::ARGBUnattenuate(pixels->data(), AWR_ICON_SIZE * 4, pixels->data(), AWR_ICON_SIZE * 4,
                            AWR_ICON_SIZE, AWR_ICON_SIZE);
    return true;
  }
}

// What a source is called: its title, or for a window whose title macOS withholds, its
// application's name. A screen's is empty: the app names screens by their place in the list.
std::string SourceName(bool window, const webrtc::DesktopCapturer::Source& source) {
  if (!source.title.empty() || !window) {
    return source.title;
  }
  @autoreleasepool {
    NSArray* windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
        kCGWindowListOptionIncludingWindow, static_cast<CGWindowID>(source.id)));
    NSDictionary* info = windows.firstObject;
    NSString* owner = info[(__bridge NSString*)kCGWindowOwnerName];
    return owner != nil ? std::string(owner.UTF8String) : std::string();
  }
}

// Writes each source `window`'s capturer lists, a thumbnail of each, and a window's icon; false
// where the capturer could not be made or could not list.
bool ListKind(bool window, void* out) {
  std::unique_ptr<webrtc::DesktopCapturer> capturer = SourceCapturer(window, /*streamed=*/false);
  webrtc::DesktopCapturer::SourceList sources;
  if (capturer == nullptr || !capturer->GetSourceList(&sources)) {
    return false;
  }
  Taken taken;
  capturer->Start(&taken);
  const int32_t kind = window ? AWR_SCREEN_WINDOW : AWR_SCREEN_DISPLAY;
  std::vector<uint8_t> thumbnail_pixels;
  std::vector<uint8_t> icon_pixels;
  for (const webrtc::DesktopCapturer::Source& source : sources) {
    // A source gone since it was listed, or one that gives no picture, is left out.
    if (!capturer->SelectSource(source.id)) {
      continue;
    }
    std::unique_ptr<webrtc::DesktopFrame> frame = Capture(*capturer, taken);
    if (frame == nullptr || frame->size().is_empty()) {
      continue;
    }
    const AwrPicture thumbnail = Thumbnail(*frame, &thumbnail_pixels);
    const bool has_icon = window && WindowIcon(source.id, &icon_pixels);
    const AwrPicture icon{icon_pixels.data(), AWR_ICON_SIZE, AWR_ICON_SIZE};
    const std::string name = SourceName(window, source);
    awr_source(out, kind, source.id, name.data(), name.size(), &thumbnail,
               has_icon ? &icon : nullptr);
  }
  return true;
}

// `library`'s formats and encoders or decoders, with `platform`'s beside them, after them in the
// order offered; a format `platform` supports is made by it.
template <typename Factory, typename Made>
class Beside : public Factory {
 public:
  Beside(std::unique_ptr<Factory> library, std::unique_ptr<Factory> platform)
      : library_(std::move(library)), platform_(std::move(platform)) {}
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override {
    std::vector<webrtc::SdpVideoFormat> formats = library_->GetSupportedFormats();
    for (const webrtc::SdpVideoFormat& format : platform_->GetSupportedFormats()) {
      formats.push_back(format);
    }
    return formats;
  }
  std::unique_ptr<Made> Create(const webrtc::Environment& env,
                               const webrtc::SdpVideoFormat& format) override {
    for (const webrtc::SdpVideoFormat& offered : platform_->GetSupportedFormats()) {
      if (format.IsSameCodec(offered)) {
        return platform_->Create(env, format);
      }
    }
    return library_->Create(env, format);
  }

 private:
  const std::unique_ptr<Factory> library_;
  const std::unique_ptr<Factory> platform_;
};

// The level of H.264 VideoToolbox is offered and encoded at: 5.2, the highest the SDK's encoder
// names a VideoToolbox level for (`ExtractProfile` in `RTCVideoEncoderH264.mm`), whose largest
// picture is 4096 by 2304 (ITU-T H.264, table A-1). The SDK asks the device's level on iOS alone
// (`RTCH264ProfileLevelId.mm`), and on macOS says 3.1, whose largest picture is 1280 by 720: a
// camera at 1080p or a screen at it would be clamped to 13 frames a second, and VideoToolbox
// refuses such a session (kVTParameterErr).
constexpr webrtc::H264Level kH264Level = webrtc::H264Level::kLevel5_2;

// `format` at `kH264Level` where it is H.264, as it was otherwise.
webrtc::SdpVideoFormat AtH264Level(webrtc::SdpVideoFormat format) {
  const std::optional<webrtc::H264ProfileLevelId> id =
      webrtc::ParseSdpForH264ProfileLevelId(format.parameters);
  if (format.name != webrtc::kH264CodecName || !id) {
    return format;
  }
  const std::optional<std::string> leveled =
      webrtc::H264ProfileLevelIdToString(webrtc::H264ProfileLevelId(id->profile, kH264Level));
  if (leveled) {
    format.parameters[webrtc::kH264FmtpProfileLevelId] = *leveled;
  }
  return format;
}

// `inner`'s formats at `kH264Level`, and what it makes made at it. An encoder is made at it
// whatever level was negotiated, so a peer that offered a lower one is sent the level its picture
// needs, as WebRTC's own OpenH264 encoder does, which leaves the level to OpenH264.
template <typename Factory, typename Made>
class AtLevel : public Factory {
 public:
  explicit AtLevel(std::unique_ptr<Factory> inner) : inner_(std::move(inner)) {}
  std::vector<webrtc::SdpVideoFormat> GetSupportedFormats() const override {
    std::vector<webrtc::SdpVideoFormat> formats;
    for (const webrtc::SdpVideoFormat& format : inner_->GetSupportedFormats()) {
      formats.push_back(AtH264Level(format));
    }
    return formats;
  }
  std::unique_ptr<Made> Create(const webrtc::Environment& env,
                               const webrtc::SdpVideoFormat& format) override {
    return inner_->Create(env, AtH264Level(format));
  }

 private:
  const std::unique_ptr<Factory> inner_;
};

}  // namespace

bool ListCameras(void* out) {
  @autoreleasepool {
    int32_t index = 0;
    for (AVCaptureDevice* device in Cameras()) {
      const char* name = device.localizedName.UTF8String;
      const char* id = device.uniqueID.UTF8String;
      awr_device(out, index++, name, strlen(name), id, strlen(id));
    }
    return true;
  }
}

std::unique_ptr<Camera> OpenCamera(const std::string& device,
                                   webrtc::VideoSinkInterface<webrtc::VideoFrame>* sink,
                                   std::string* error) {
  @autoreleasepool {
    AVCaptureDevice* camera = nil;
    NSString* wanted = [NSString stringWithUTF8String:device.c_str()];
    for (AVCaptureDevice* listed in Cameras()) {
      if ([listed.uniqueID isEqualToString:wanted]) {
        camera = listed;
      }
    }
    if (camera == nil) {
      *error = "the camera is no longer connected";
      return nullptr;
    }
    NSInteger fps = AWR_CAMERA_FPS;
    AVCaptureDeviceFormat* format = NearestFormat(camera, &fps);
    if (format == nil) {
      *error = "the camera offers no format to capture in";
      return nullptr;
    }
    AspenCameraFrames* frames = [[AspenCameraFrames alloc] initWithSink:sink];
    RTC_OBJC_TYPE(RTCCameraVideoCapturer)* capturer =
        [[RTC_OBJC_TYPE(RTCCameraVideoCapturer) alloc] initWithDelegate:frames];
    dispatch_semaphore_t started = dispatch_semaphore_create(0);
    __block NSError* failure = nil;
    [capturer startCaptureWithDevice:camera
                              format:format
                                 fps:fps
                   completionHandler:^(NSError* why) {
                     failure = why;
                     dispatch_semaphore_signal(started);
                   }];
    auto opened = std::make_unique<SdkCamera>(capturer, frames);
    if (dispatch_semaphore_wait(started, dispatch_time(DISPATCH_TIME_NOW, kCameraWait)) != 0) {
      *error = "the camera did not start in time";
      return nullptr;
    }
    if (failure != nil) {
      *error = failure.localizedDescription.UTF8String;
      return nullptr;
    }
    return opened;
  }
}

bool ScreenPickerAvailable() {
  return webrtc::GenericCapturerSckWithPickerAvailable();
}

std::unique_ptr<Screen> OpenScreen(int fps) {
  if (@available(macOS 14.0, *)) {
    webrtc::DesktopCaptureOptions options = webrtc::DesktopCaptureOptions::CreateDefault();
    options.set_allow_sck_capturer(true);
    options.set_allow_sck_system_picker(true);
    std::unique_ptr<webrtc::DesktopCapturer> capturer =
        webrtc::DesktopCapturer::CreateGenericCapturer(options);
    if (capturer == nullptr) {
      return nullptr;
    }
    capturer->SetMaxFrameRate(fps);
    return std::make_unique<PickerScreen>(std::move(capturer), [[AspenPickerWatch alloc] init]);
  }
  return nullptr;
}

bool OwnPickerAvailable() {
  return true;
}

bool ListSources(void* out) {
  @autoreleasepool {
    // Screens first, then windows, as the picker shows them.
    return ListKind(/*window=*/false, out) && ListKind(/*window=*/true, out);
  }
}

std::unique_ptr<Screen> OpenSource(bool window, int64_t source, int fps) {
  std::unique_ptr<webrtc::DesktopCapturer> capturer = SourceCapturer(window, /*streamed=*/true);
  if (capturer == nullptr || !capturer->SelectSource(source)) {
    return nullptr;
  }
  capturer->SetMaxFrameRate(fps);
  return std::make_unique<SourceScreen>(std::move(capturer));
}

std::unique_ptr<webrtc::VideoEncoderFactory> VideoEncoders(
    std::unique_ptr<webrtc::VideoEncoderFactory> library) {
  return std::make_unique<Beside<webrtc::VideoEncoderFactory, webrtc::VideoEncoder>>(
      std::move(library),
      std::make_unique<AtLevel<webrtc::VideoEncoderFactory, webrtc::VideoEncoder>>(
          webrtc::ObjCToNativeVideoEncoderFactory(
              [[RTC_OBJC_TYPE(RTCVideoEncoderFactoryH264) alloc] init])));
}

std::unique_ptr<webrtc::VideoDecoderFactory> VideoDecoders(
    std::unique_ptr<webrtc::VideoDecoderFactory> library) {
  return std::make_unique<Beside<webrtc::VideoDecoderFactory, webrtc::VideoDecoder>>(
      std::move(library),
      std::make_unique<AtLevel<webrtc::VideoDecoderFactory, webrtc::VideoDecoder>>(
          webrtc::ObjCToNativeVideoDecoderFactory(
              [[RTC_OBJC_TYPE(RTCVideoDecoderFactoryH264) alloc] init])));
}

}  // namespace aspen_platform
