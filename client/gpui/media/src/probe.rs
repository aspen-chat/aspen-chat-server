//! What a file holds, read from as little of it as its container needs: its length, and the
//! tracks of sound and picture a player would play.

use crate::source::{Failure, RemoteFile};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::video::VideoCodecId;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

/// What a file holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Info {
    /// How long it plays, in seconds, where its container says; a stream written as it was
    /// recorded may not.
    pub duration: Option<f64>,
    /// The track of sound a player plays, the container's default.
    pub audio: Option<u32>,
    /// The track of picture a player shows, and what it is.
    pub video: Option<VideoTrack>,
}

/// A track of picture.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoTrack {
    pub id: u32,
    pub codec: VideoCodecId,
    /// Its size in pixels, as its container gives it.
    pub width: u32,
    pub height: u32,
}

/// Why a file could not be read as media.
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeFailure {
    /// The file itself could not be read.
    Read(Failure),
    /// It was read, and is no container this build reads, or is damaged.
    Unreadable(String),
}

impl std::fmt::Display for ProbeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeFailure::Read(failure) => failure.fmt(f),
            ProbeFailure::Unreadable(why) => write!(f, "the file is not readable media: {why}"),
        }
    }
}

/// A file opened for playing: its demuxer, and what it holds.
pub struct Opened {
    pub format: Box<dyn FormatReader>,
    pub info: Info,
}

/// The buffer Symphonia reads a file through. Its reads are of the file's blocks, which are
/// kept, so this need be no larger than its least.
const STREAM_BUFFER: usize = 64 << 10;

/// Opens `file`, whose media type, as the attachment says, is `content_type`, reading only what
/// its container needs to say what it holds.
pub fn open(file: RemoteFile, content_type: Option<&str>) -> Result<Opened, ProbeFailure> {
    let failure = file.failure_handle();
    let stream = MediaSourceStream::new(
        Box::new(file),
        MediaSourceStreamOptions {
            buffer_len: STREAM_BUFFER,
        },
    );
    let mut hint = Hint::new();
    if let Some(content_type) = content_type {
        hint.mime_type(content_type);
    }
    let format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|error| match failure.take() {
            Some(failure) => ProbeFailure::Read(failure),
            None => ProbeFailure::Unreadable(error.to_string()),
        })?;
    let info = info_of(format.as_ref());
    Ok(Opened { format, info })
}

fn info_of(format: &dyn FormatReader) -> Info {
    let audio = format
        .default_track(symphonia::core::formats::TrackType::Audio)
        .map(|track| track.id);
    let video = format
        .default_track(symphonia::core::formats::TrackType::Video)
        .and_then(|track| match &track.codec_params {
            Some(CodecParameters::Video(params)) => Some(VideoTrack {
                id: track.id,
                codec: params.codec,
                width: params.width.map_or(0, u32::from),
                height: params.height.map_or(0, u32::from),
            }),
            _ => None,
        });
    // The longest of the tracks played, or where none says, the container's own (Matroska's
    // segment duration).
    let duration = [audio, video.as_ref().map(|video| video.id)]
        .into_iter()
        .flatten()
        .filter_map(|id| format.tracks().iter().find(|track| track.id == id))
        .filter_map(track_duration)
        .fold(None, |longest: Option<f64>, seconds| {
            Some(longest.map_or(seconds, |longest| longest.max(seconds)))
        })
        .or_else(|| {
            let media = format.media_info();
            let seconds = media
                .time_base?
                .calc_duration(media.duration?)?
                .as_secs_f64();
            (seconds.is_finite() && seconds > 0.0).then_some(seconds)
        });
    Info {
        duration,
        audio,
        video,
    }
}

/// How long `track` plays, in seconds, where its container says.
pub fn track_duration(track: &Track) -> Option<f64> {
    let time_base = track.time_base?;
    let duration = track.duration?;
    let seconds = time_base.calc_duration(duration)?.as_secs_f64();
    (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Memory, fixture, open_fixture};
    use std::sync::Arc;

    #[test]
    fn each_container_says_how_long_it_plays() {
        for (name, seconds) in [
            ("tone.mp3", Some(2.0)),
            ("tone.m4a", Some(2.0)),
            ("tone.ogg", Some(2.0)),
            ("tone.opus", Some(2.0)),
            ("tone.wav", Some(2.0)),
            ("tone.flac", Some(2.0)),
            ("stereo.m4a", Some(2.0)),
            ("sync-h264.mp4", Some(3.0)),
            ("sync-h264-index-last.mov", Some(3.0)),
            ("sync-vp9.webm", Some(3.0)),
            ("sync-vp8.webm", Some(3.0)),
            ("sync-av1.webm", Some(3.0)),
            ("flashes-hevc.mov", Some(3.0)),
            ("flashes-vp9.webm", Some(3.0)),
            // Written as it was recorded, with no length.
            ("unknown-length.webm", None),
        ] {
            let info = open_fixture(name).info;
            match (info.duration, seconds) {
                (Some(found), Some(seconds)) => {
                    assert!((found - seconds).abs() < 0.03, "{name}: {found}")
                }
                (found, seconds) => assert_eq!(found, seconds, "{name}"),
            }
        }
    }

    #[test]
    fn a_video_names_its_tracks() {
        let info = open_fixture("sync-h264.mp4").info;
        assert!(info.audio.is_some());
        let video = info.video.unwrap();
        assert_eq!((video.width, video.height), (64, 48));
        assert!(open_fixture("flashes-vp9.webm").info.audio.is_none());
        assert!(open_fixture("tone.mp3").info.video.is_none());
    }

    #[test]
    fn an_index_at_the_end_is_read_without_the_middle() {
        // A file larger than the blocks read at its two ends, its index after its samples: a
        // free box put before its index, after its samples, so their offsets hold.
        let bytes = fixture("sync-h264-index-last.mov");
        let mut at = 0;
        let moov = loop {
            let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            if &bytes[at + 4..at + 8] == b"moov" {
                break at;
            }
            at += size;
        };
        let free = (crate::source::BLOCK * 8) as usize;
        let mut padded = bytes[..moov].to_vec();
        padded.extend_from_slice(&(free as u32).to_be_bytes());
        padded.extend_from_slice(b"free");
        padded.resize(padded.len() + free - 8, 0);
        padded.extend_from_slice(&bytes[moov..]);
        let memory = Memory::new(padded);
        let file = RemoteFile::open(memory, "f", Arc::default()).unwrap();
        let read = file.bytes_read();
        assert_eq!(open(file, None).unwrap().info.duration, Some(3.0));
        assert!(
            read.load(std::sync::atomic::Ordering::Relaxed) < crate::source::BLOCK * 4,
            "{}",
            read.load(std::sync::atomic::Ordering::Relaxed)
        );
    }

    #[test]
    fn what_is_no_media_is_unreadable() {
        let file = RemoteFile::open(Memory::new(vec![7; 5000]), "f", Arc::default()).unwrap();
        assert!(matches!(open(file, None), Err(ProbeFailure::Unreadable(_))));
    }
}
