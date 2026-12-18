//! H.264 on Linux: OpenH264, loaded at run time (`openh264`'s `libloading`) from one of two
//! places, the system's first ([`find`]):
//!
//! - **The system's package.** Where a distribution's package installed OpenH264 at one of the
//!   paths [`SYSTEM_LIBRARIES`] names, the app uses it. The package manager vouches for that file,
//!   so it needs neither a hash of Cisco's nor the reader's consent: it is opened by that exact
//!   path, never by a soname the dynamic linker resolves through `LD_LIBRARY_PATH`, and used only
//!   where the version it reports is one whose interface the `openh264` crate is built against
//!   ([`SUPPORTED_RELEASES`]) and it makes a decoder (Fedora installs a stand-in that makes none,
//!   `noopenh264`, at the same path until the reader chooses the real one).
//! - **Cisco's build**, which the reader's device fetches from Cisco itself, as Cisco's licence of
//!   its patents requires, once the reader agrees ([`RELEASE`], [`unpack`]). It is loaded only
//!   where its SHA-256 is one of Cisco's releases the `openh264` crate knows, so a library put in
//!   its place is refused rather than run.
//!
//! OpenH264 takes Annex B and gives pictures in the order they are shown, which for a stream
//! with B-frames is not the order its packets come in; it gives no stamp back. Each picture is
//! stamped with the earliest stamp of a packet still waiting for its picture, which is the
//! presentation order the decoder keeps.
//!
//! Calls decode and encode H.264 through the same library ([`call`]), which [`Current`] holds for
//! everything that uses it, so a download or a removal reaches the players and the calls alike.

pub mod call;

use crate::video::{
    Color, Image, Planes, VideoCodecParameters, VideoDecoder, VideoDecoders, annex_b, codecs,
    nal_length_size,
};
use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource as _;
use openh264_sys2::{API as _, OpenH264Version};
use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use symphonia::core::codecs::video::well_known::extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG;

/// Where the popular distributions' packages of OpenH264 2.6 and 2.7 (soname 8) put its
/// library, from the root of the system's files, each from the package's own file list:
///
/// - `usr/lib/x86_64-linux-gnu/libopenh264.so.8` and `usr/lib/aarch64-linux-gnu/…`: Debian 13 and
///   later, and Ubuntu 26.04 and later, `libopenh264-8` (packages.debian.org and
///   packages.ubuntu.com, `libopenh264-8`'s file lists; `libopenh264-cisco8` swaps Cisco's build in
///   at the same path).
/// - `usr/lib64/libopenh264.so.8`: Fedora 43 and later, `openh264` from Cisco's repository
///   (`codecs.fedoraproject.org/openh264/44/x86_64/Packages/o/openh264-2.6.0-3.fc44.x86_64.rpm`);
///   Fedora's `noopenh264` stand-in is there too until the reader swaps it. openSUSE, `libopenh264-8`
///   from Cisco's repository (`codecs.opensuse.org/openh264/openSUSE_Tumbleweed/x86_64/`).
/// - `usr/lib/libopenh264.so.8`: Arch Linux, `openh264` (archlinux.org/packages/extra/x86_64/openh264).
///
/// Older releases (Ubuntu 24.04's `libopenh264-7`, Debian 12's) are soname 7, an interface the
/// `openh264` crate is not built against, so they are not looked for.
#[cfg(target_arch = "x86_64")]
pub const SYSTEM_LIBRARIES: &[&str] = &[
    "usr/lib/x86_64-linux-gnu/libopenh264.so.8",
    "usr/lib64/libopenh264.so.8",
    "usr/lib/libopenh264.so.8",
];
#[cfg(target_arch = "aarch64")]
pub const SYSTEM_LIBRARIES: &[&str] = &[
    "usr/lib/aarch64-linux-gnu/libopenh264.so.8",
    "usr/lib64/libopenh264.so.8",
    "usr/lib/libopenh264.so.8",
];
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub const SYSTEM_LIBRARIES: &[&str] = &[];

/// The releases of OpenH264 (major, minor) whose interface the `openh264` crate is built against:
/// its bindings are 2.7.0's, and 2.6 shares their soname and layout, the two releases whose
/// Cisco builds it holds the hashes of.
pub const SUPPORTED_RELEASES: &[(u32, u32)] = &[(2, 6), (2, 7)];

/// Cisco's build for this machine, which the reader's device fetches from Cisco: bzip2'd, at
/// Cisco's address, `compressed_bytes` long as Cisco serves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    pub url: &'static str,
    pub compressed_bytes: u64,
}

/// Cisco's build of the newest release [`SUPPORTED_RELEASES`] names, for this machine's
/// architecture; `None` where Cisco builds none.
pub const RELEASE: Option<Release> = if cfg!(target_arch = "x86_64") {
    Some(Release {
        url: "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2",
        compressed_bytes: 628_667,
    })
} else if cfg!(target_arch = "aarch64") {
    Some(Release {
        url: "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux-arm64.8.so.bz2",
        compressed_bytes: 629_040,
    })
} else if cfg!(target_arch = "x86") {
    Some(Release {
        url: "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux32.8.so.bz2",
        compressed_bytes: 626_565,
    })
} else if cfg!(target_arch = "arm") {
    Some(Release {
        url: "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux-arm.8.so.bz2",
        compressed_bytes: 567_698,
    })
} else {
    None
};

/// The most a download of Cisco's build is read to: several times what Cisco serves.
pub const MOST_COMPRESSED_BYTES: usize = 4 << 20;

/// The most Cisco's build is unpacked to: its 2.7.0 library is 1.7 MB.
const MOST_LIBRARY_BYTES: u64 = 16 << 20;

/// The name Cisco's build is kept under, in the directory the app keeps it in.
pub const CISCO_FILE: &str = "libopenh264.so";

/// Where OpenH264 was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A package of the system's, at one of [`SYSTEM_LIBRARIES`].
    System,
    /// Cisco's build, which the reader agreed to download.
    Cisco,
}

/// A release of OpenH264, as its library reports it (`WelsGetCodecVersionEx`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub revision: u32,
}

impl Version {
    pub fn supported(self) -> bool {
        SUPPORTED_RELEASES.contains(&(self.major, self.minor))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.revision)
    }
}

/// A library that may be used, and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub origin: Origin,
    pub version: Version,
}

/// Why a library is not used.
#[derive(Debug)]
pub enum Refusal {
    /// Nothing is there.
    Missing,
    /// It could not be read or loaded as OpenH264.
    Unloadable(String),
    /// Its release's interface is not one the decoder is built against.
    Unsupported(Version),
    /// It loads but makes no decoder: a stand-in such as Fedora's `noopenh264`.
    DecodesNothing(String),
    /// Offered as Cisco's build, its SHA-256 (given) is none of Cisco's releases.
    NotCisco(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Missing => f.write_str("no library is there"),
            Refusal::Unloadable(why) => write!(f, "it was not loaded: {why}"),
            Refusal::Unsupported(version) => write!(
                f,
                "it is OpenH264 {version}, whose interface the decoder is not built against"
            ),
            Refusal::DecodesNothing(why) => write!(f, "it makes no decoder: {why}"),
            Refusal::NotCisco(sha256) => {
                write!(f, "its SHA-256 {sha256} is none of Cisco's releases")
            }
        }
    }
}

/// The library H.264 is decoded and encoded with now, or none: one handle the app sets as a
/// library is found, downloaded, or removed, and every clone reads, so the players and the calls'
/// WebRTC factories follow it without being made again.
#[derive(Clone, Debug, Default)]
pub struct Current(Arc<RwLock<Option<Found>>>);

impl Current {
    pub fn new(found: Option<Found>) -> Current {
        Current(Arc::new(RwLock::new(found)))
    }

    pub fn get(&self) -> Option<Found> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn set(&self, found: Option<Found>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = found;
    }
}

/// The library to decode H.264 with: the system's at the first of [`SYSTEM_LIBRARIES`] under
/// `root` that may be used, else Cisco's build kept at `cisco` where it may be; `None` where
/// neither may. Each refused is logged.
pub fn find(root: &Path, cisco: &Path) -> Option<Found> {
    choose(candidates(root, cisco), check)
}

/// The places [`find`] looks, in its order.
fn candidates(root: &Path, cisco: &Path) -> Vec<(PathBuf, Origin)> {
    SYSTEM_LIBRARIES
        .iter()
        .map(|path| (root.join(path), Origin::System))
        .chain([(cisco.to_owned(), Origin::Cisco)])
        .collect()
}

/// The first of `candidates` that `check` passes.
fn choose(
    candidates: Vec<(PathBuf, Origin)>,
    check: impl Fn(&Path, Origin) -> Result<Version, Refusal>,
) -> Option<Found> {
    candidates
        .into_iter()
        .find_map(|(path, origin)| match check(&path, origin) {
            Ok(version) => Some(Found {
                path,
                origin,
                version,
            }),
            Err(Refusal::Missing) => None,
            Err(refusal) => {
                log::info!("not decoding H.264 with {}: {refusal}", path.display());
                None
            }
        })
}

/// Whether the library at `path` may be used as `origin`'s: loaded as [`load`] loads it, and
/// able to make a decoder.
pub fn check(path: &Path, origin: Origin) -> Result<Version, Refusal> {
    let (api, version) = load(path, origin)?;
    Decoder::with_api_config(api, DecoderConfig::new())
        .map_err(|why| Refusal::DecodesNothing(why.to_string()))?;
    Ok(version)
}

/// The library at `path`, loaded: Cisco's only where its hash is one of Cisco's releases, and
/// either only where it reports a release in [`SUPPORTED_RELEASES`].
fn load(path: &Path, origin: Origin) -> Result<(OpenH264API, Version), Refusal> {
    if !path.exists() {
        return Err(Refusal::Missing);
    }
    let api = match origin {
        Origin::Cisco => OpenH264API::from_blob_path(path).map_err(|error| match error {
            openh264_sys2::Error::InvalidHash(sha256) => Refusal::NotCisco(sha256),
            openh264_sys2::Error::LibLoading(why) => Refusal::Unloadable(why.to_string()),
            openh264_sys2::Error::Io(why) => Refusal::Unloadable(why.to_string()),
        })?,
        // SAFETY: what is unsafe is calling a function of a release whose interface differs
        // from the bindings'. Loading resolves each function's address and calls none; the one
        // called before the release is known, `WelsGetCodecVersionEx`, has taken a pointer to the
        // same four `unsigned int`s in every release, and nothing else is called unless the
        // release is one the bindings are of. The package manager vouches for the file itself.
        Origin::System => unsafe { OpenH264API::from_blob_path_unchecked(path) }
            .map_err(|why| Refusal::Unloadable(why.to_string()))?,
    };
    let mut reported = OpenH264Version::default();
    // SAFETY: as above; the struct is the one `WelsGetCodecVersionEx` writes.
    unsafe { api.WelsGetCodecVersionEx(&mut reported) };
    let version = Version {
        major: reported.uMajor,
        minor: reported.uMinor,
        revision: reported.uRevision,
    };
    if !version.supported() {
        return Err(Refusal::Unsupported(version));
    }
    Ok((api, version))
}

/// Unpacks `compressed`, Cisco's build as [`RELEASE`] serves it, into `into` ([`CISCO_FILE`] in
/// the directory the app keeps it in), only where it is one of Cisco's releases and makes a
/// decoder: it is written beside `into` first and checked there, so a file that fails is never
/// kept, nor put in place of one that works.
pub fn unpack(compressed: &[u8], into: &Path) -> Result<Found, Refusal> {
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(compressed)
        .take(MOST_LIBRARY_BYTES + 1)
        .read_to_end(&mut library)
        .map_err(|why| Refusal::Unloadable(format!("it did not unpack: {why}")))?;
    if library.len() as u64 > MOST_LIBRARY_BYTES {
        return Err(Refusal::Unloadable(format!(
            "it unpacks past {MOST_LIBRARY_BYTES} bytes"
        )));
    }
    let directory = into.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)
        .map_err(|why| Refusal::Unloadable(format!("{}: {why}", directory.display())))?;
    let unchecked = into.with_extension("unchecked");
    let written = std::fs::write(&unchecked, &library)
        .map_err(|why| Refusal::Unloadable(format!("{}: {why}", unchecked.display())))
        .and_then(|()| check(&unchecked, Origin::Cisco))
        .and_then(|version| {
            std::fs::rename(&unchecked, into)
                .map(|()| version)
                .map_err(|why| Refusal::Unloadable(format!("{}: {why}", into.display())))
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&unchecked);
    }
    written.map(|version| Found {
        path: into.to_owned(),
        origin: Origin::Cisco,
        version,
    })
}

/// The decoders of the library found, checked again as each track opens: a package may have
/// been upgraded since, or Cisco's build removed.
pub struct OpenH264 {
    library: PathBuf,
    origin: Origin,
}

impl OpenH264 {
    pub fn of(found: &Found) -> OpenH264 {
        OpenH264 {
            library: found.path.clone(),
            origin: found.origin,
        }
    }

    /// Cisco's build at `library`.
    pub fn cisco(library: PathBuf) -> OpenH264 {
        OpenH264 {
            library,
            origin: Origin::Cisco,
        }
    }
}

impl VideoDecoders for OpenH264 {
    fn open(&self, params: &VideoCodecParameters) -> Result<Box<dyn VideoDecoder>, String> {
        if params.codec != codecs::CODEC_ID_H264 {
            return Err("OpenH264 decodes H.264 alone".into());
        }
        let parameter_sets = params
            .extra_data
            .iter()
            .find(|extra| extra.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .map(|extra| annex_b::avc_parameter_sets(&extra.data))
            .unwrap_or_default();
        let mut decoder = H264 {
            library: self.library.clone(),
            origin: self.origin,
            decoder: open(&self.library, self.origin)?,
            length_size: nal_length_size(params),
            parameter_sets,
            waiting: BTreeSet::new(),
            sent_parameter_sets: false,
        };
        decoder.reset_state();
        Ok(Box::new(decoder))
    }
}

fn open(library: &Path, origin: Origin) -> Result<Decoder, String> {
    let (api, _) = load(library, origin).map_err(|refusal| {
        format!(
            "OpenH264 at {} was not loaded: {refusal}",
            library.display()
        )
    })?;
    // Each decode gives a picture only once the decoder has the one shown next: flushing after
    // each would give B-frames' pictures out of their order.
    Decoder::with_api_config(api, DecoderConfig::new().flush_after_decode(Flush::NoFlush))
        .map_err(|why| format!("OpenH264 did not start: {why}"))
}

struct H264 {
    library: PathBuf,
    origin: Origin,
    decoder: Decoder,
    length_size: usize,
    /// The stream's parameter sets in Annex B, from its decoder configuration record, sent before
    /// the first packet after each reset.
    parameter_sets: Vec<u8>,
    /// The stamps of the packets sent whose pictures have not come out.
    waiting: BTreeSet<i64>,
    sent_parameter_sets: bool,
}

impl H264 {
    fn reset_state(&mut self) {
        self.waiting.clear();
        self.sent_parameter_sets = false;
    }
}

impl VideoDecoder for H264 {
    fn decode(&mut self, packet: &[u8], pts: i64) -> Result<Vec<Image>, String> {
        let mut stream = Vec::with_capacity(packet.len() + self.parameter_sets.len() + 16);
        if !self.sent_parameter_sets {
            stream.extend_from_slice(&self.parameter_sets);
            self.sent_parameter_sets = true;
        }
        stream.extend(annex_b::packet(packet, self.length_size));
        self.waiting.insert(pts);
        let decoded = match self.decoder.decode(&stream) {
            Ok(decoded) => decoded,
            Err(why) => {
                self.waiting.remove(&pts);
                return Err(format!("OpenH264 refused a packet: {why}"));
            }
        };
        let Some(picture) = decoded else {
            return Ok(Vec::new());
        };
        // Stamped with the earliest stamp still waiting.
        let image = self.waiting.pop_first().map(|pts| image(&picture, pts));
        Ok(image.into_iter().collect())
    }

    fn flush(&mut self) -> Vec<Image> {
        let remaining = match self.decoder.flush_remaining() {
            Ok(remaining) => remaining,
            Err(why) => {
                log::info!("OpenH264 held pictures it could not give: {why}");
                return Vec::new();
            }
        };
        let mut waiting = std::mem::take(&mut self.waiting).into_iter();
        remaining
            .iter()
            .filter_map(|picture| waiting.next().map(|pts| image(picture, pts)))
            .collect()
    }

    fn reset(&mut self) {
        // OpenH264 has no way to drop what it holds but to start again.
        match open(&self.library, self.origin) {
            Ok(decoder) => self.decoder = decoder,
            Err(why) => log::warn!("{why}; decoding on from where it was"),
        }
        self.reset_state();
    }
}

/// `picture`'s planes, copied out of the decoder's buffers, which its next decode reuses.
fn image(picture: &DecodedYUV<'_>, pts: i64) -> Image {
    let (width, height) = picture.dimensions();
    let (y_stride, u_stride, v_stride) = picture.strides();
    let chroma_rows = height.div_ceil(2);
    let rows = |plane: &[u8], stride: usize, rows: usize| {
        plane[..(stride * rows).min(plane.len())].to_vec()
    };
    Image {
        pts,
        width: width as u32,
        height: height as u32,
        planes: Planes::I420 {
            y: rows(picture.y(), y_stride, height),
            y_stride,
            u: rows(picture.u(), u_stride, chroma_rows),
            u_stride,
            v: rows(picture.v(), v_stride, chroma_rows),
            v_stride,
        },
        // OpenH264 does not say what the stream's colour information says.
        color: Color::guessed(height as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{is_white, sync_offsets};
    use std::sync::Arc;
    use std::time::Duration;

    /// Cisco's library, where `ASPEN_OPENH264` names it: a check of a build that has fetched it
    /// (`libopenh264-2.7.0-linux64.8.so` from `ciscobinary.openh264.org`).
    fn library() -> Option<PathBuf> {
        let library = std::env::var_os("ASPEN_OPENH264").map(PathBuf::from);
        if library.is_none() {
            eprintln!("ASPEN_OPENH264 names no OpenH264 library, so H.264 is not checked");
        }
        library
    }

    /// A directory of the test's own, emptied and removed when it is dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("openh264-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        /// Writes `bytes` at `path` within it, making the directories on the way.
        fn put(&self, path: &str, bytes: &[u8]) -> PathBuf {
            let at = self.0.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, bytes).unwrap();
            at
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const RELEASE_2_7: Version = Version {
        major: 2,
        minor: 7,
        revision: 0,
    };

    /// A check that passes each path `good` names as `RELEASE_2_7`, refuses each `old` names as
    /// 2.4's interface, and finds nothing anywhere else.
    fn checking<'a>(
        good: &'a [&'a Path],
        old: &'a [&'a Path],
    ) -> impl Fn(&Path, Origin) -> Result<Version, Refusal> + 'a {
        move |path, _| {
            if good.contains(&path) {
                Ok(RELEASE_2_7)
            } else if old.contains(&path) {
                Err(Refusal::Unsupported(Version {
                    major: 2,
                    minor: 4,
                    revision: 1,
                }))
            } else {
                Err(Refusal::Missing)
            }
        }
    }

    #[test]
    fn the_systems_library_comes_before_ciscos() {
        let (root, cisco) = (Path::new("/root"), Path::new("/data/libopenh264.so"));
        let system = root.join(SYSTEM_LIBRARIES[0]);
        let found = choose(candidates(root, cisco), checking(&[&system, cisco], &[]));
        assert_eq!(
            found,
            Some(Found {
                path: system,
                origin: Origin::System,
                version: RELEASE_2_7,
            })
        );
    }

    #[test]
    fn a_system_library_of_another_interface_is_passed_over() {
        let (root, cisco) = (Path::new("/root"), Path::new("/data/libopenh264.so"));
        let old = root.join(SYSTEM_LIBRARIES[0]);
        let found = choose(candidates(root, cisco), checking(&[cisco], &[&old]));
        assert_eq!(found.map(|found| found.origin), Some(Origin::Cisco));
        let found = choose(candidates(root, cisco), checking(&[], &[&old]));
        assert_eq!(found, None, "an old release was chosen");
    }

    #[test]
    fn only_the_releases_the_bindings_are_of_are_supported() {
        for (major, minor, supported) in [
            (2, 7, true),
            (2, 6, true),
            (2, 5, false),
            (2, 4, false),
            (2, 8, false),
            (3, 0, false),
            (0, 0, false),
        ] {
            let version = Version {
                major,
                minor,
                revision: 0,
            };
            assert_eq!(version.supported(), supported, "{version}");
        }
    }

    #[test]
    fn what_is_no_library_at_a_system_path_is_refused() {
        let root = Scratch::new("not-a-library");
        root.put(SYSTEM_LIBRARIES[0], b"not a library");
        let refused = check(&root.0.join(SYSTEM_LIBRARIES[0]), Origin::System);
        assert!(
            matches!(refused, Err(Refusal::Unloadable(_))),
            "{refused:?}"
        );
        assert_eq!(find(&root.0, &root.0.join(CISCO_FILE)), None);
    }

    #[test]
    fn a_library_cisco_did_not_build_is_refused() {
        let scratch = Scratch::new("not-cisco");
        let fake = scratch.put(CISCO_FILE, b"not a library");
        let refused = check(&fake, Origin::Cisco);
        assert!(matches!(refused, Err(Refusal::NotCisco(_))), "{refused:?}");
        let params = VideoCodecParameters {
            codec: codecs::CODEC_ID_H264,
            ..Default::default()
        };
        assert!(
            OpenH264::cisco(fake).open(&params).is_err(),
            "a library of unknown make was loaded"
        );
    }

    #[test]
    fn a_download_that_is_not_ciscos_build_is_never_kept() {
        let scratch = Scratch::new("unpack");
        let into = scratch.0.join(CISCO_FILE);
        let mut compressed = Vec::new();
        std::io::Write::write_all(
            &mut bzip2::write::BzEncoder::new(&mut compressed, bzip2::Compression::fast()),
            b"not a library",
        )
        .unwrap();
        let refused = unpack(&compressed, &into);
        assert!(matches!(refused, Err(Refusal::NotCisco(_))), "{refused:?}");
        let refused = unpack(b"not bzip2", &into);
        assert!(
            matches!(refused, Err(Refusal::Unloadable(_))),
            "{refused:?}"
        );
        let left: Vec<_> = std::fs::read_dir(&scratch.0).unwrap().collect();
        assert!(left.is_empty(), "a refused download was kept: {left:?}");
    }

    #[test]
    fn a_supported_library_at_a_system_path_is_used_unhashed() {
        let Some(library) = library() else {
            return;
        };
        let root = Scratch::new("system");
        let bytes = std::fs::read(&library).unwrap();
        let mut changed = bytes.clone();
        // A byte past the end of what is loaded, so the copy loads as the release it is while
        // its hash is no longer Cisco's, as a distribution's own build is not.
        changed.push(0);
        root.put(SYSTEM_LIBRARIES[0], &changed);
        let found = find(&root.0, &root.0.join(CISCO_FILE)).expect("the system's library");
        assert_eq!(found.origin, Origin::System);
        assert!(found.version.supported(), "{}", found.version);
        assert!(matches!(
            check(&found.path, Origin::Cisco),
            Err(Refusal::NotCisco(_))
        ));
        let params = VideoCodecParameters {
            codec: codecs::CODEC_ID_H264,
            ..Default::default()
        };
        assert!(OpenH264::of(&found).open(&params).is_ok());
    }

    #[test]
    fn ciscos_build_unpacks_into_place() {
        let Some(library) = library() else {
            return;
        };
        let scratch = Scratch::new("cisco");
        let mut compressed = Vec::new();
        std::io::Write::write_all(
            &mut bzip2::write::BzEncoder::new(&mut compressed, bzip2::Compression::fast()),
            &std::fs::read(&library).unwrap(),
        )
        .unwrap();
        let into = scratch.0.join(CISCO_FILE);
        let found = unpack(&compressed, &into).expect("Cisco's build");
        assert_eq!(found.origin, Origin::Cisco);
        assert_eq!(find(&scratch.0.join("no-system"), &into), Some(found));
    }

    /// A library of a release whose interface the bindings are not of, where
    /// `ASPEN_OPENH264_UNSUPPORTED` names one (Ubuntu 24.04's `libopenh264.so.7`, OpenH264 2.4.1).
    #[test]
    fn a_system_library_of_an_unsupported_release_is_refused() {
        let Some(library) = std::env::var_os("ASPEN_OPENH264_UNSUPPORTED").map(PathBuf::from)
        else {
            eprintln!("ASPEN_OPENH264_UNSUPPORTED names no library, so its refusal is not checked");
            return;
        };
        let root = Scratch::new("unsupported");
        root.put(SYSTEM_LIBRARIES[0], &std::fs::read(&library).unwrap());
        let refused = check(&root.0.join(SYSTEM_LIBRARIES[0]), Origin::System);
        assert!(
            matches!(refused, Err(Refusal::Unsupported(_))),
            "{refused:?}"
        );
        assert_eq!(find(&root.0, &root.0.join(CISCO_FILE)), None);
    }

    /// A stand-in that loads and decodes nothing, where `ASPEN_OPENH264_STAND_IN` names one
    /// (Fedora's `noopenh264`, `/usr/lib64/libopenh264.so.8`).
    #[test]
    fn a_stand_in_at_a_system_path_is_refused() {
        let Some(library) = std::env::var_os("ASPEN_OPENH264_STAND_IN").map(PathBuf::from) else {
            eprintln!("ASPEN_OPENH264_STAND_IN names no library, so its refusal is not checked");
            return;
        };
        let root = Scratch::new("stand-in");
        root.put(SYSTEM_LIBRARIES[1], &std::fs::read(&library).unwrap());
        let refused = check(&root.0.join(SYSTEM_LIBRARIES[1]), Origin::System);
        assert!(
            matches!(refused, Err(Refusal::DecodesNothing(_))),
            "{refused:?}"
        );
        assert_eq!(find(&root.0, &root.0.join(CISCO_FILE)), None);
    }

    #[test]
    fn each_h264_picture_is_shown_when_the_sound_beside_it_is_heard() {
        let Some(library) = library() else {
            return;
        };
        for name in ["sync-h264.mp4", "sync-h264-index-last.mov"] {
            let offsets = sync_offsets(
                name,
                Arc::new(OpenH264::cisco(library.clone())),
                Duration::from_millis(60),
                is_white,
            );
            eprintln!("{name}: each flash's picture is {offsets:.3?} s from its beep");
            for offset in offsets {
                assert!(
                    offset.abs() < 0.010,
                    "{name}: a picture is {offset:.3} s from its sound"
                );
            }
        }
    }
}
