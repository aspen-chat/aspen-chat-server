// A factory of the platform's video codecs beside the library's own, which each platform's part
// (`linux.cc`, `mac.mm`) makes its `VideoEncoders` and `VideoDecoders` of.

#ifndef ASPEN_WEBRTC_BESIDE_H_
#define ASPEN_WEBRTC_BESIDE_H_

#include <memory>
#include <utility>
#include <vector>

#include "api/environment/environment.h"
#include "api/video_codecs/sdp_video_format.h"

namespace aspen_platform {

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

}  // namespace aspen_platform

#endif  // ASPEN_WEBRTC_BESIDE_H_
