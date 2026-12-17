//! A file's sound, decoded and brought to what a [`Ring`](crate::output::Ring) holds: stereo at
//! [`RATE`].
//!
//! Symphonia decodes AAC, MP3, Vorbis, FLAC, ALAC, PCM, and ADPCM; Opus, which it does not, is
//! `opus-pure`'s. Sound with more channels than two is mixed down as ITU-R BS.775 mixes it, the
//! low-frequency channel left out; mono is played on both sides. Sound at another rate is
//! resampled by `rubato`, whose delay is taken off so the sound keeps its time.

use crate::output::{CHANNELS, RATE};
use audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};
use symphonia::core::audio::{Channels, Position};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia::core::codecs::audio::{
    AudioCodecParameters, AudioDecoder as SymphoniaDecoder, AudioDecoderOptions,
};
use symphonia::core::formats::Track;
use symphonia::core::packet::Packet;
use symphonia::core::units::TimeBase;

/// How many frames the resampler takes at a time.
const CHUNK: usize = 1024;

/// The longest an Opus packet decodes to: 120 ms at 48 kHz.
const MAX_OPUS_FRAMES: usize = 5760;

/// Why a track's sound cannot be played.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplayable(pub String);

impl std::fmt::Display for Unplayable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// What decoding a packet gave: stereo at [`RATE`], from `start` seconds into the file.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Decoded {
    pub start: f64,
    pub samples: Vec<f32>,
}

impl Decoded {
    pub fn frames(&self) -> usize {
        self.samples.len() / CHANNELS
    }

    pub fn end(&self) -> f64 {
        self.start + self.frames() as f64 / f64::from(RATE)
    }

    /// Drops what comes before `at` seconds.
    pub fn drop_before(&mut self, at: f64) {
        let early = ((at - self.start) * f64::from(RATE)).round();
        if early <= 0.0 {
            return;
        }
        let frames = (early as usize).min(self.frames());
        self.samples.drain(..frames * CHANNELS);
        self.start += frames as f64 / f64::from(RATE);
    }
}

/// A track's sound decoder.
pub struct AudioDecoder {
    codec: Codec,
    /// Where each channel the codec gives goes, in the order it gives them, and the rate it
    /// gives them at, as the last packet decoded to: a stream may change either.
    sides: Vec<Side>,
    rate: u32,
    time_base: Option<TimeBase>,
    /// How many ticks of `time_base` a packet's timestamp is ahead of when it is presented: an
    /// Ogg Opus stream's pre-skip, which Symphonia leaves in its timestamps.
    lead: i64,
    resampler: Option<Resampling>,
    /// The time of the next frame out, once a packet has set it.
    next: Option<f64>,
    /// The codec's output, interleaved in its own channels.
    raw: Vec<f32>,
}

enum Codec {
    Symphonia(Box<dyn SymphoniaDecoder>),
    Opus(Box<Opus>),
}

struct Opus {
    decoder: OpusAny,
    channels: usize,
    gain: f32,
    out: Vec<f32>,
}

/// The single-stream decoder is boxed: it holds its state inline, some ten kilobytes.
enum OpusAny {
    Single(Box<opus_pure::OpusDecoder>),
    Multi(opus_pure::OpusMSDecoder),
}

/// Where one of a codec's channels is mixed: into the left, the right, both at the centre's
/// level, or neither.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Left(f32),
    Right(f32),
    Both(f32),
    Neither,
}

/// −3 dB, the level a centre or surround channel is mixed in at.
const MINUS_3_DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

struct Resampling {
    resampler: Fft<f32>,
    /// Stereo frames at the file's rate, waiting for a whole chunk.
    pending: Vec<f32>,
    out: Vec<f32>,
    /// How many frames out are still the resampler's delay, to be dropped.
    delay_left: usize,
    /// Frames in since the last reset, and out, so the tail flushed at the end is cut where the
    /// sound ends.
    frames_in: u64,
    frames_out: u64,
}

impl AudioDecoder {
    /// A decoder for `track`, a track of sound.
    pub fn new(track: &Track) -> Result<AudioDecoder, Unplayable> {
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(Unplayable("the track is not sound".into()));
        };
        let (codec, sides, lead) = if params.codec == CODEC_ID_OPUS {
            let (opus, sides) = Opus::new(params)?;
            // Ogg gives the pre-skip as the track's delay and stamps packets from before it;
            // Matroska and MP4 stamp them from after it, and give no delay.
            let lead = track.delay.map_or(0, i64::from);
            (Codec::Opus(Box::new(opus)), sides, lead)
        } else {
            let decoder = symphonia::default::get_codecs()
                .make_audio_decoder(params, &AudioDecoderOptions::default())
                .map_err(|error| Unplayable(format!("no decoder for the sound: {error}")))?;
            (Codec::Symphonia(decoder), Vec::new(), 0)
        };
        Ok(AudioDecoder {
            codec,
            sides,
            rate: RATE,
            time_base: track.time_base,
            lead,
            resampler: None,
            next: None,
            raw: Vec::new(),
        })
    }

    /// Forgets what came before, as after a seek: the next packet sets the time again.
    pub fn reset(&mut self) {
        match &mut self.codec {
            Codec::Symphonia(decoder) => decoder.reset(),
            Codec::Opus(opus) => opus.reset(),
        }
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        self.next = None;
    }

    /// Decodes `packet`; a packet that does not decode is skipped, as a browser skips it, and
    /// gives nothing.
    pub fn decode(&mut self, packet: &Packet) -> Decoded {
        let start_time = self.time_of(packet);
        self.raw.clear();
        let decoded = match &mut self.codec {
            Codec::Symphonia(decoder) => match decoder.decode(packet) {
                Ok(buffer) => {
                    buffer.copy_to_vec_interleaved(&mut self.raw);
                    let spec = buffer.spec();
                    let (rate, channels) = (spec.rate(), spec.channels().clone());
                    self.follow(rate, &channels)
                }
                Err(error) => {
                    log::info!("a packet of sound did not decode: {error}");
                    false
                }
            },
            Codec::Opus(opus) => opus.decode(packet, &mut self.raw),
        };
        if !decoded {
            // What follows still keeps its time from its own packet.
            self.next = None;
            return Decoded::default();
        }
        let start = *self.next.get_or_insert(start_time);
        let mut stereo = mix_down(&self.raw, &self.sides);
        if let Some(resampler) = &mut self.resampler {
            stereo = resampler.push(&stereo, false);
        }
        let decoded = Decoded {
            start,
            samples: stereo,
        };
        self.next = Some(decoded.end());
        decoded
    }

    /// What the resampler still holds at the end of the sound.
    pub fn finish(&mut self) -> Decoded {
        let Some(resampler) = &mut self.resampler else {
            return Decoded::default();
        };
        let samples = resampler.push(&[], true);
        let decoded = Decoded {
            start: self.next.unwrap_or(0.0),
            samples,
        };
        self.next = Some(decoded.end());
        decoded
    }

    /// Takes the rate and channels a packet decoded to, making the mix and resampler for them
    /// when they change; false where they cannot be played.
    fn follow(&mut self, rate: u32, channels: &Channels) -> bool {
        let sides = match sides_of(channels) {
            Ok(sides) => sides,
            Err(why) => {
                log::info!("a packet of sound cannot be played: {why}");
                return false;
            }
        };
        if sides != self.sides {
            self.sides = sides;
        }
        if rate != self.rate || (self.resampler.is_none() && rate != RATE) {
            self.rate = rate;
            self.resampler = match rate {
                RATE => None,
                rate => match Resampling::new(rate) {
                    Ok(resampling) => Some(resampling),
                    Err(why) => {
                        log::info!("a packet of sound cannot be played: {why}");
                        return false;
                    }
                },
            };
        }
        true
    }

    /// The time, in seconds, of the first frame `packet` decodes to that is kept. Symphonia
    /// stamps a packet with where its frames start, those it trims from its start included.
    fn time_of(&self, packet: &Packet) -> f64 {
        let Some(time_base) = self.time_base else {
            return 0.0;
        };
        let ticks = i128::from(packet.pts.get()) - i128::from(self.lead)
            + i128::from(packet.trim_start.get());
        ticks as f64 * f64::from(time_base.numer.get()) / f64::from(time_base.denom.get())
    }
}

impl Opus {
    fn new(params: &AudioCodecParameters) -> Result<(Opus, Vec<Side>), Unplayable> {
        let head = params
            .extra_data
            .as_deref()
            .and_then(OpusHead::parse)
            .ok_or_else(|| Unplayable("the Opus stream has no OpusHead".into()))?;
        let channels = usize::from(head.channels);
        let unplayable = |error: opus_pure::Error| Unplayable(format!("Opus: {error}"));
        let decoder = match head.family {
            0 if channels <= 2 => OpusAny::Single(Box::new(
                opus_pure::OpusDecoder::new(RATE as i32, channels).map_err(unplayable)?,
            )),
            1 if (1..=8).contains(&channels) => OpusAny::Multi(
                opus_pure::OpusMSDecoder::new(RATE as i32, channels, 1).map_err(unplayable)?,
            ),
            family => {
                return Err(Unplayable(format!(
                    "Opus mapping family {family} with {channels} channels"
                )));
            }
        };
        let sides = vorbis_sides(channels)?;
        Ok((
            Opus {
                decoder,
                channels,
                gain: 10f32.powf(f32::from(head.gain_q8) / 256.0 / 20.0),
                out: vec![0.0; MAX_OPUS_FRAMES * channels],
            },
            sides,
        ))
    }

    fn reset(&mut self) {
        let reset = match &mut self.decoder {
            OpusAny::Single(decoder) => decoder.reset_state(),
            OpusAny::Multi(decoder) => decoder.reset_state(),
        };
        if let Err(error) = reset {
            log::warn!("the Opus decoder did not reset: {error}");
        }
    }

    /// Decodes `packet` into `raw`, less what it says to trim from either end.
    fn decode(&mut self, packet: &Packet, raw: &mut Vec<f32>) -> bool {
        let frames = match &mut self.decoder {
            OpusAny::Single(decoder) => {
                decoder.decode(&packet.data, MAX_OPUS_FRAMES, &mut self.out)
            }
            OpusAny::Multi(decoder) => decoder.decode(&packet.data, MAX_OPUS_FRAMES, &mut self.out),
        };
        let frames = match frames {
            Ok(frames) => frames,
            Err(error) => {
                log::info!("an Opus packet did not decode: {error}");
                return false;
            }
        };
        // Opus's time base is 1/48000, so its trims are frames.
        let start = (packet.trim_start.get() as usize).min(frames);
        let end = frames
            .saturating_sub(packet.trim_end.get() as usize)
            .max(start);
        raw.extend(
            self.out[start * self.channels..end * self.channels]
                .iter()
                .map(|sample| sample * self.gain),
        );
        true
    }
}

/// The parts of an Ogg Opus identification header (RFC 7845, section 5.1) decoding needs,
/// which Matroska and MP4 carry as the track's private data too.
struct OpusHead {
    channels: u8,
    gain_q8: i16,
    family: u8,
}

impl OpusHead {
    fn parse(data: &[u8]) -> Option<OpusHead> {
        if data.len() < 19 || &data[..8] != b"OpusHead" || data[8] >> 4 != 0 {
            return None;
        }
        Some(OpusHead {
            channels: data[9],
            gain_q8: i16::from_le_bytes([data[16], data[17]]),
            family: data[18],
        })
    }
}

impl Resampling {
    fn new(rate: u32) -> Result<Resampling, Unplayable> {
        let resampler = Fft::<f32>::new(
            rate as usize,
            RATE as usize,
            CHUNK,
            CHANNELS,
            FixedSync::Input,
        )
        .map_err(|error| Unplayable(format!("no resampler from {rate} Hz: {error}")))?;
        let delay_left = resampler.output_delay();
        let out = vec![0.0; resampler.output_frames_max() * CHANNELS];
        Ok(Resampling {
            resampler,
            pending: Vec::new(),
            out,
            delay_left,
            frames_in: 0,
            frames_out: 0,
        })
    }

    fn reset(&mut self) {
        self.resampler.reset();
        self.pending.clear();
        self.delay_left = self.resampler.output_delay();
        self.frames_in = 0;
        self.frames_out = 0;
    }

    /// Resamples `stereo`, answering what came out, less the resampler's delay; at the `end`,
    /// what it still holds too, up to where the sound ends.
    fn push(&mut self, stereo: &[f32], end: bool) -> Vec<f32> {
        self.pending.extend_from_slice(stereo);
        self.frames_in += (stereo.len() / CHANNELS) as u64;
        let mut result = Vec::new();
        loop {
            let need = self.resampler.input_frames_next();
            let have = self.pending.len() / CHANNELS;
            let partial = if have >= need {
                None
            } else if end && (have > 0 || self.owed() > 0) {
                Some(have)
            } else {
                break;
            };
            let input = if partial.is_some() {
                let mut padded = self.pending.clone();
                padded.resize(need * CHANNELS, 0.0);
                padded
            } else {
                self.pending[..need * CHANNELS].to_vec()
            };
            let indexing = Indexing {
                input_offset: 0,
                output_offset: 0,
                partial_len: partial,
                active_channels_mask: None,
            };
            let frames_out = self.out.len() / CHANNELS;
            let written = match (
                InterleavedSlice::new(&input, CHANNELS, need),
                InterleavedSlice::new_mut(&mut self.out, CHANNELS, frames_out),
            ) {
                (Ok(input), Ok(mut output)) => {
                    match self
                        .resampler
                        .process_into_buffer(&input, &mut output, Some(&indexing))
                    {
                        Ok((_, written)) => written,
                        Err(error) => {
                            log::warn!("the resampler failed: {error}");
                            break;
                        }
                    }
                }
                _ => break,
            };
            let used = partial.unwrap_or(need);
            self.pending.drain(..used * CHANNELS);
            let skipped = written.min(self.delay_left);
            self.delay_left -= skipped;
            let mut kept = written - skipped;
            if end {
                kept = kept.min(self.owed() as usize);
            }
            result.extend_from_slice(&self.out[skipped * CHANNELS..(skipped + kept) * CHANNELS]);
            self.frames_out += kept as u64;
            if partial.is_some() && self.owed() == 0 {
                break;
            }
        }
        result
    }

    /// How many frames out the sound taken in so far comes to, less those already given.
    fn owed(&self) -> u64 {
        let ratio = self.resampler.resample_ratio();
        ((self.frames_in as f64 * ratio).round() as u64).saturating_sub(self.frames_out)
    }
}

/// Where each of `channels` goes, in the order Symphonia gives them.
fn sides_of(channels: &Channels) -> Result<Vec<Side>, Unplayable> {
    match channels {
        Channels::Positioned(positions) => {
            let count = positions.bits().count_ones();
            if count == 1 {
                return Ok(vec![Side::Both(1.0)]);
            }
            Ok(positions
                .iter()
                .map(|position| match position {
                    Position::FRONT_LEFT => Side::Left(1.0),
                    Position::FRONT_RIGHT => Side::Right(1.0),
                    Position::FRONT_CENTER => Side::Both(MINUS_3_DB),
                    Position::LFE1 => Side::Neither,
                    Position::REAR_LEFT | Position::SIDE_LEFT | Position::FRONT_LEFT_CENTER => {
                        Side::Left(MINUS_3_DB)
                    }
                    Position::REAR_RIGHT | Position::SIDE_RIGHT | Position::FRONT_RIGHT_CENTER => {
                        Side::Right(MINUS_3_DB)
                    }
                    // Every other place (rear centre, the heights) is heard on both sides.
                    _ => Side::Both(0.5),
                })
                .collect())
        }
        Channels::Discrete(1) => Ok(vec![Side::Both(1.0)]),
        Channels::Discrete(2) => Ok(vec![Side::Left(1.0), Side::Right(1.0)]),
        // Channels with no place given beyond two are heard on both sides alike.
        Channels::Discrete(count) => Ok(vec![Side::Both(0.5); usize::from(*count)]),
        other => Err(Unplayable(format!("sound in channels {other:?}"))),
    }
}

/// Where each channel of Opus's mapping family 1 goes, in Vorbis's order (RFC 7845, section
/// 5.1.1.2).
fn vorbis_sides(channels: usize) -> Result<Vec<Side>, Unplayable> {
    use Side::{Both, Left, Neither, Right};
    let centre = Both(MINUS_3_DB);
    let (left, right) = (Left(1.0), Right(1.0));
    let (back_left, back_right) = (Left(MINUS_3_DB), Right(MINUS_3_DB));
    Ok(match channels {
        1 => vec![Both(1.0)],
        2 => vec![left, right],
        3 => vec![left, centre, right],
        4 => vec![left, right, back_left, back_right],
        5 => vec![left, centre, right, back_left, back_right],
        6 => vec![left, centre, right, back_left, back_right, Neither],
        7 => vec![
            left,
            centre,
            right,
            back_left,
            back_right,
            Both(0.5),
            Neither,
        ],
        8 => vec![
            left, centre, right, back_left, back_right, back_left, back_right, Neither,
        ],
        _ => return Err(Unplayable(format!("Opus in {channels} channels"))),
    })
}

/// Mixes `raw`, interleaved in `sides.len()` channels, to stereo, scaled so that what is mixed
/// into a side cannot add past full scale.
fn mix_down(raw: &[f32], sides: &[Side]) -> Vec<f32> {
    let count = sides.len();
    if count == 0 {
        return Vec::new();
    }
    if sides == [Side::Left(1.0), Side::Right(1.0)] {
        return raw.to_vec();
    }
    let (left_sum, right_sum) = sides
        .iter()
        .fold((0.0f32, 0.0f32), |(l, r), side| match side {
            Side::Left(level) => (l + level, r),
            Side::Right(level) => (l, r + level),
            Side::Both(level) => (l + level, r + level),
            Side::Neither => (l, r),
        });
    let scale = 1.0 / left_sum.max(right_sum).max(1.0);
    let mut stereo = Vec::with_capacity(raw.len() / count * CHANNELS);
    for frame in raw.chunks_exact(count) {
        let (mut left, mut right) = (0.0, 0.0);
        for (sample, side) in frame.iter().zip(sides) {
            match side {
                Side::Left(level) => left += sample * level,
                Side::Right(level) => right += sample * level,
                Side::Both(level) => {
                    left += sample * level;
                    right += sample * level;
                }
                Side::Neither => {}
            }
        }
        stereo.push(left * scale);
        stereo.push(right * scale);
    }
    stereo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_is_heard_on_both_sides_at_its_level() {
        assert_eq!(
            mix_down(&[0.5, -0.25], &[Side::Both(1.0)]),
            [0.5, 0.5, -0.25, -0.25]
        );
    }

    #[test]
    fn five_one_mixes_down_without_passing_full_scale() {
        let sides = vorbis_sides(6).unwrap();
        let stereo = mix_down(&[1.0; 6], &sides);
        assert!(stereo.iter().all(|sample| *sample <= 1.0 + 1e-6));
        assert!(stereo[0] > 0.99);
    }

    #[test]
    fn an_opus_head_is_read() {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2, 0x38, 0x01, 0x80, 0xbb, 0, 0, 0x00, 0x01, 0]);
        let parsed = OpusHead::parse(&head).unwrap();
        assert_eq!(
            (parsed.channels, parsed.gain_q8, parsed.family),
            (2, 256, 0)
        );
        assert!(OpusHead::parse(&head[..18]).is_none());
    }

    #[test]
    fn decoded_sound_drops_what_comes_before_a_time() {
        let mut decoded = Decoded {
            start: 1.0,
            samples: vec![0.0; 4800 * CHANNELS],
        };
        decoded.drop_before(1.05);
        assert_eq!(decoded.frames(), 2400);
        assert!((decoded.start - 1.05).abs() < 1e-9);
        decoded.drop_before(0.0);
        assert_eq!(decoded.frames(), 2400);
    }

    #[test]
    fn resampling_keeps_the_sounds_length_and_time() {
        let mut resampling = Resampling::new(44_100).unwrap();
        let input: Vec<f32> = (0..44_100)
            .flat_map(|at| {
                let value = (at as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin();
                [value, value]
            })
            .collect();
        let mut out = Vec::new();
        for chunk in input.chunks(2000) {
            out.extend(resampling.push(chunk, false));
        }
        out.extend(resampling.push(&[], true));
        assert_eq!(out.len() / CHANNELS, 48_000);
        // The sine starts at its start: the resampler's delay is gone.
        let first_peak = out
            .chunks(CHANNELS)
            .position(|frame| frame[0] > 0.99)
            .unwrap();
        // A quarter of a 440 Hz cycle at 48 kHz is 27 frames.
        assert!((first_peak as i64 - 27).abs() <= 2, "{first_peak}");
    }
}

#[cfg(test)]
pub(crate) mod fixture_tests {
    use super::*;
    use crate::testing::open_fixture;

    /// The whole of a fixture's sound as a player keeps it: from its start, at the ring's rate.
    pub(crate) fn decode_all(name: &str) -> Decoded {
        let opened = open_fixture(name);
        let mut format = opened.format;
        let id = opened.info.audio.expect("a track of sound");
        let track = format
            .tracks()
            .iter()
            .find(|track| track.id == id)
            .unwrap()
            .clone();
        let mut decoder = AudioDecoder::new(&track).unwrap();
        let mut all = Decoded::default();
        let mut started = false;
        while let Ok(Some(packet)) = format.next_packet() {
            if packet.track_id != id {
                continue;
            }
            let mut decoded = decoder.decode(&packet);
            decoded.drop_before(0.0);
            if decoded.samples.is_empty() {
                continue;
            }
            if !started {
                all.start = decoded.start;
                started = true;
            }
            all.samples.extend(decoded.samples);
        }
        all.samples.extend(decoder.finish().samples);
        all
    }

    /// Where the sound first passes `level`, in seconds from the start of what was kept.
    fn onset(decoded: &Decoded, level: f32) -> f64 {
        let frame = decoded
            .samples
            .chunks(CHANNELS)
            .position(|frame| frame[0].abs() > level)
            .expect("sound");
        frame as f64 / f64::from(RATE)
    }

    #[test]
    fn every_kind_of_sound_decodes_to_its_length_from_its_start() {
        for name in [
            "tone.mp3",
            "tone.m4a",
            "tone.ogg",
            "tone.opus",
            "tone.wav",
            "tone.flac",
            "stereo.m4a",
            "unknown-length.webm",
        ] {
            let decoded = decode_all(name);
            let seconds = decoded.frames() as f64 / f64::from(RATE);
            assert!(
                (decoded.start).abs() < 0.001,
                "{name} starts at {}",
                decoded.start
            );
            assert!((seconds - 2.0).abs() < 0.03, "{name} lasts {seconds}");
            // The tone is there from its first moment: no encoder's priming before it.
            assert!(
                onset(&decoded, 0.05) < 0.005,
                "{name} begins at {}",
                onset(&decoded, 0.05)
            );
        }
    }

    #[test]
    fn each_beep_of_a_video_is_where_its_flash_is() {
        for name in [
            "sync-h264.mp4",
            "sync-vp8.webm",
            "sync-vp9.webm",
            "sync-av1.webm",
        ] {
            let decoded = decode_all(name);
            // Each beep's onset: where the sound passes a level after a tenth of a second quiet.
            let mut onsets = Vec::new();
            let mut quiet_since = 0usize;
            for (at, frame) in decoded.samples.chunks(CHANNELS).enumerate() {
                if frame[0].abs() > 0.05 {
                    if at - quiet_since > RATE as usize / 10 {
                        onsets.push(decoded.start + at as f64 / f64::from(RATE));
                    }
                    quiet_since = at;
                }
            }
            assert_eq!(
                onsets.len(),
                crate::testing::FLASHES.len(),
                "{name}: {onsets:?}"
            );
            for (onset, flash) in onsets.iter().zip(crate::testing::FLASHES) {
                assert!(
                    (onset - flash).abs() < 0.002,
                    "{name}: a beep at {onset:.4} s"
                );
            }
        }
    }

    #[test]
    fn stereo_keeps_its_sides_apart() {
        let decoded = decode_all("stereo.m4a");
        // 440 Hz on the left and 880 Hz on the right: count each side's cycles, each a rise
        // from below a little under zero to above a little over it, past the codec's noise.
        let crossings = |side: usize| {
            let mut below = false;
            let mut count = 0;
            for frame in decoded.samples.chunks(CHANNELS) {
                if frame[side] < -0.02 {
                    below = true;
                } else if frame[side] > 0.02 && below {
                    below = false;
                    count += 1;
                }
            }
            count
        };
        let (left, right) = (crossings(0), crossings(1));
        assert!((left as i64 - 880).abs() < 10, "{left}");
        assert!((right as i64 - 1760).abs() < 10, "{right}");
    }
}
