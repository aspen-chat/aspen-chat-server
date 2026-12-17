//! Plays the sounds and videos messages carry, as the TypeScript client's `<audio>` and `<video>`
//! play them (`InlineAudio` and `InlineVideo` in `Attachments.tsx`), on the desktops.
//!
//! A file is read from the deployment's storage a range at a time ([`source`]), only as far as
//! its length needs until it is played ([`probe`]), then demuxed by Symphonia and decoded: its
//! sound by Symphonia's decoders and Opus's ([`audio`]), its picture by the decoders the app
//! hands it ([`video`]): the WebRTC library's libvpx and dav1d where the app links it, on Linux
//! OpenH264, the system's package's or Cisco's build ([`openh264`]), and on macOS VideoToolbox's
//! H.264 and HEVC ([`videotoolbox`]). What is heard is the clock ([`output`]): each picture is
//! shown when the sound beside it is heard, so the two stay in step whatever the speaker's delay
//! ([`player`]).
//!
//! Nothing here draws or reaches the network itself: the app hands a player what reads ranges
//! of a file, the speaker it plays to, and the decoders its build has, and draws the frames it
//! takes.

#[cfg(not(target_family = "wasm"))]
pub mod audio;
#[cfg(not(target_family = "wasm"))]
pub mod frame;
#[cfg(target_os = "linux")]
pub mod openh264;
#[cfg(not(target_family = "wasm"))]
pub mod output;
#[cfg(not(target_family = "wasm"))]
pub mod player;
#[cfg(not(target_family = "wasm"))]
pub mod probe;
#[cfg(not(target_family = "wasm"))]
pub mod source;
#[cfg(not(target_family = "wasm"))]
pub mod sps;
#[cfg(all(not(target_family = "wasm"), any(test, feature = "testing")))]
pub mod testing;
#[cfg(not(target_family = "wasm"))]
pub mod video;
#[cfg(target_os = "macos")]
pub mod videotoolbox;
