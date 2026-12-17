//! A file in a deployment's storage, read a range at a time as the demuxer moves through it, so a
//! file's length is learned from its start (and, for some containers, its end) without reading
//! the rest, and playing reads only as far as it has played, as a browser's media element reads.
//!
//! Ranges are read in blocks of [`BLOCK`], the last [`KEPT_BLOCKS`] of them kept, so the demuxer's
//! small reads and its looks back (a container's index, read once and then the samples it names)
//! cost one request each, not one each. A read that follows the one before it reads
//! [`READ_AHEAD`] blocks at once. Storage that answers a range with the whole file (`200`) is read
//! whole, up to [`MAX_WHOLE`], and played from memory.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read as _, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How much is read in one block.
pub const BLOCK: u64 = 256 << 10;

/// How many blocks are kept: 16 MiB, enough that a container's index and the samples around the
/// position are each read once.
pub const KEPT_BLOCKS: usize = 64;

/// How many blocks a read that follows the one before it reads at once: 1 MiB.
pub const READ_AHEAD: u64 = 4;

/// The largest file kept in memory when its storage answers ranges with the whole file.
pub const MAX_WHOLE: usize = 64 << 20;

/// How many times a read that went unanswered is tried again, waiting [`RETRY_WAIT`] doubled each
/// time, before playing fails.
const RETRIES: u32 = 3;
const RETRY_WAIT: Duration = Duration::from_millis(500);

/// What reads ranges of files: the app's network, natively. Called on a player's own thread,
/// which it blocks until the read is answered.
pub trait Fetch: Send + Sync {
    /// Reads bytes `start..end` of `url` (to its end where `end` is `None`) with no credentials,
    /// as a browser reads a media element's source; at most `max` bytes of an answer are kept.
    fn read(&self, url: &str, start: u64, end: Option<u64>, max: usize) -> Result<Answer, Failure>;
}

/// What storage answered a range with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The range's bytes, or the file's from its start when `whole`.
    pub bytes: Vec<u8>,
    /// The file's whole length, where the answer says it (`Content-Range`, or `Content-Length` of
    /// a whole answer).
    pub length: Option<u64>,
    /// Whether storage answered with the whole file rather than the range (`200`, not `206`).
    pub whole: bool,
}

/// Why a file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Storage answered with a status that is no file (`403`, `404`), which asking again would
    /// meet again.
    Refused(u16),
    /// No answer came, or the connection broke; it may pass.
    Unanswered(String),
    /// The whole file was answered, and it is larger than [`MAX_WHOLE`].
    TooLarge,
    /// The player stopped while the read waited.
    Stopped,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Refused(status) => write!(f, "storage answered {status}"),
            Failure::Unanswered(cause) => write!(f, "storage did not answer: {cause}"),
            Failure::TooLarge => write!(f, "storage takes no ranges, and the file is too large"),
            Failure::Stopped => write!(f, "the player stopped"),
        }
    }
}

/// Why the last read of a [`RemoteFile`] failed, until taken.
#[derive(Clone, Default)]
pub struct FailureHandle(Arc<Mutex<Option<Failure>>>);

impl FailureHandle {
    fn set(&self, failure: Failure) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(failure);
    }

    pub fn take(&self) -> Option<Failure> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }
}

/// A file read a block at a time, for a demuxer to read and seek through.
pub struct RemoteFile {
    fetch: Arc<dyn Fetch>,
    url: String,
    length: u64,
    position: u64,
    blocks: HashMap<u64, Arc<[u8]>>,
    /// The kept blocks, least recently read first.
    order: VecDeque<u64>,
    /// The whole file, where storage answered with it.
    whole: Option<Arc<[u8]>>,
    /// The block read last, so a read of the next reads ahead.
    last: Option<u64>,
    stop: Arc<AtomicBool>,
    /// What went wrong last, which an `io::Error` cannot carry whole through the demuxer.
    failure: FailureHandle,
    /// How many bytes have been read from storage, for the checks.
    read: Arc<AtomicU64>,
}

impl RemoteFile {
    /// Opens `url`, reading its first block to learn its length. `stop`, once set, ends every
    /// read that waits.
    pub fn open(fetch: Arc<dyn Fetch>, url: &str, stop: Arc<AtomicBool>) -> Result<Self, Failure> {
        let mut file = RemoteFile {
            fetch,
            url: url.to_owned(),
            length: 0,
            position: 0,
            blocks: HashMap::new(),
            order: VecDeque::new(),
            whole: None,
            last: None,
            stop,
            failure: FailureHandle::default(),
            read: Arc::new(AtomicU64::new(0)),
        };
        let answer = file.fetch_with_retries(0, Some(BLOCK))?;
        match (answer.whole, answer.length) {
            (true, _) => {
                file.length = answer.bytes.len() as u64;
                file.whole = Some(answer.bytes.into());
            }
            (false, Some(length)) => {
                file.length = length;
                file.keep(0, answer.bytes.into());
                file.last = Some(0);
            }
            // A range answered without the length it is out of cannot be sought within.
            (false, None) => return Err(Failure::Unanswered("no length was given".into())),
        }
        Ok(file)
    }

    /// The file's length in bytes.
    pub fn len(&self) -> u64 {
        self.length
    }

    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// What has been read from storage so far, in bytes, shared so a check can watch it while
    /// the file is read elsewhere.
    pub fn bytes_read(&self) -> Arc<AtomicU64> {
        self.read.clone()
    }

    /// What tells why a read failed, which stays with whoever reads the file through another
    /// reader.
    pub fn failure_handle(&self) -> FailureHandle {
        self.failure.clone()
    }

    fn fetch_with_retries(&mut self, start: u64, end: Option<u64>) -> Result<Answer, Failure> {
        let mut wait = RETRY_WAIT;
        let mut attempt = 0;
        loop {
            if self.stop.load(Ordering::Acquire) {
                return Err(Failure::Stopped);
            }
            match self.fetch.read(&self.url, start, end, MAX_WHOLE) {
                Ok(answer) => {
                    if answer.whole
                        && answer
                            .length
                            .is_some_and(|length| length > MAX_WHOLE as u64)
                    {
                        return Err(Failure::TooLarge);
                    }
                    self.read
                        .fetch_add(answer.bytes.len() as u64, Ordering::Relaxed);
                    return Ok(answer);
                }
                Err(Failure::Unanswered(cause)) if attempt < RETRIES => {
                    log::info!("reading {} again after {wait:?}: {cause}", self.url);
                    let deadline = std::time::Instant::now() + wait;
                    while std::time::Instant::now() < deadline {
                        if self.stop.load(Ordering::Acquire) {
                            return Err(Failure::Stopped);
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    wait *= 2;
                    attempt += 1;
                }
                Err(failure) => return Err(failure),
            }
        }
    }

    fn keep(&mut self, index: u64, bytes: Arc<[u8]>) {
        if self.blocks.insert(index, bytes).is_none() {
            self.order.push_back(index);
        }
        while self.order.len() > KEPT_BLOCKS {
            if let Some(oldest) = self.order.pop_front() {
                self.blocks.remove(&oldest);
            }
        }
    }

    /// Block `index`, read from storage unless kept, with the blocks after it a sequential read
    /// will want next.
    fn block(&mut self, index: u64) -> Result<Arc<[u8]>, Failure> {
        if let Some(block) = self.blocks.get(&index) {
            let block = block.clone();
            self.order.retain(|kept| *kept != index);
            self.order.push_back(index);
            self.last = Some(index);
            return Ok(block);
        }
        let sequential = self.last.is_some_and(|last| last + 1 == index);
        let last_block = self.length.div_ceil(BLOCK).saturating_sub(1);
        let mut through = if sequential {
            (index + READ_AHEAD - 1).min(last_block)
        } else {
            index
        };
        // Blocks already kept are not read again.
        while through > index && self.blocks.contains_key(&through) {
            through -= 1;
        }
        let start = index * BLOCK;
        let end = ((through + 1) * BLOCK).min(self.length);
        let answer = self.fetch_with_retries(start, Some(end))?;
        if answer.whole {
            if answer.bytes.len() as u64 != self.length {
                return Err(Failure::Unanswered(
                    "the file changed while it was read".into(),
                ));
            }
            self.whole = Some(answer.bytes.into());
            self.blocks.clear();
            self.order.clear();
            return self.block_of_whole(index);
        }
        if answer.bytes.len() as u64 != end - start {
            return Err(Failure::Unanswered(format!(
                "{} bytes came of a range of {}",
                answer.bytes.len(),
                end - start
            )));
        }
        let mut first = None;
        for (at, chunk) in answer.bytes.chunks(BLOCK as usize).enumerate() {
            let block: Arc<[u8]> = chunk.into();
            if at == 0 {
                first = Some(block.clone());
            }
            self.keep(index + at as u64, block);
        }
        self.last = Some(index);
        first.ok_or_else(|| Failure::Unanswered("an empty range came".into()))
    }

    fn block_of_whole(&self, index: u64) -> Result<Arc<[u8]>, Failure> {
        let whole = self.whole.as_ref().ok_or(Failure::Stopped)?;
        let start = (index * BLOCK) as usize;
        let end = (start + BLOCK as usize).min(whole.len());
        Ok(whole[start..end].into())
    }
}

impl io::Read for RemoteFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length || out.is_empty() {
            return Ok(0);
        }
        if let Some(whole) = &self.whole {
            let start = self.position as usize;
            let count = out.len().min(whole.len() - start);
            out[..count].copy_from_slice(&whole[start..start + count]);
            self.position += count as u64;
            return Ok(count);
        }
        let index = self.position / BLOCK;
        let block = match self.block(index) {
            Ok(block) => block,
            Err(failure) => {
                let error = io::Error::other(failure.to_string());
                self.failure.set(failure);
                return Err(error);
            }
        };
        let within = (self.position - index * BLOCK) as usize;
        if within >= block.len() {
            return Ok(0);
        }
        let count = out.len().min(block.len() - within);
        out[..count].copy_from_slice(&block[within..within + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for RemoteFile {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
        };
        match position {
            Some(position) => {
                self.position = position;
                Ok(position)
            }
            None => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a seek before the file's start",
            )),
        }
    }
}

impl symphonia::core::io::MediaSource for RemoteFile {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.length)
    }
}

/// Reads the whole of `file` from where it is, for the checks.
pub fn read_rest(file: &mut RemoteFile) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    file.read_to_end(&mut all)?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Memory;

    fn patterned(length: usize) -> Vec<u8> {
        (0..length).map(|at| (at % 251) as u8).collect()
    }

    #[test]
    fn a_file_reads_back_whole_through_its_blocks() {
        let bytes = patterned((BLOCK * 9 + 1234) as usize);
        let memory = Memory::new(bytes.clone());
        let mut file = RemoteFile::open(memory, "f", Arc::default()).unwrap();
        assert_eq!(file.len(), bytes.len() as u64);
        assert_eq!(read_rest(&mut file).unwrap(), bytes);
    }

    #[test]
    fn a_sequential_read_reads_ahead_and_a_jump_reads_one_block() {
        let bytes = patterned((BLOCK * 20) as usize);
        let memory = Memory::new(bytes.clone());
        let mut file = RemoteFile::open(memory.clone(), "f", Arc::default()).unwrap();
        let mut out = vec![0; 10];
        file.seek(SeekFrom::Start(BLOCK + 5)).unwrap();
        file.read_exact(&mut out).unwrap();
        assert_eq!(out, bytes[(BLOCK + 5) as usize..(BLOCK + 15) as usize]);
        file.seek(SeekFrom::Start(BLOCK * 15)).unwrap();
        file.read_exact(&mut out).unwrap();
        let asked = memory.asked.lock().unwrap().clone();
        assert_eq!(
            asked,
            vec![
                (0, Some(BLOCK)),
                // The block after the first: read ahead.
                (BLOCK, Some(BLOCK * (1 + READ_AHEAD))),
                // A jump: one block.
                (BLOCK * 15, Some(BLOCK * 16)),
            ]
        );
    }

    #[test]
    fn a_files_end_is_read_without_its_middle() {
        let bytes = patterned((BLOCK * 40) as usize);
        let memory = Memory::new(bytes.clone());
        let mut file = RemoteFile::open(memory.clone(), "f", Arc::default()).unwrap();
        file.seek(SeekFrom::End(-100)).unwrap();
        let rest = read_rest(&mut file).unwrap();
        assert_eq!(rest, bytes[bytes.len() - 100..]);
        assert_eq!(
            file.bytes_read().load(Ordering::Relaxed),
            BLOCK * 2,
            "the first block and the last, nothing between"
        );
    }

    #[test]
    fn storage_that_takes_no_ranges_is_read_whole_once() {
        let bytes = patterned((BLOCK * 3 + 7) as usize);
        let memory = Arc::new(Memory {
            bytes: bytes.clone(),
            ranges: false,
            asked: Mutex::new(Vec::new()),
        });
        let mut file = RemoteFile::open(memory.clone(), "f", Arc::default()).unwrap();
        file.seek(SeekFrom::Start(BLOCK * 2)).unwrap();
        assert_eq!(read_rest(&mut file).unwrap(), bytes[(BLOCK * 2) as usize..]);
        assert_eq!(memory.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_stopped_read_fails_as_stopped() {
        let memory = Memory::new(patterned(100));
        let stop = Arc::new(AtomicBool::new(true));
        assert_eq!(
            RemoteFile::open(memory, "f", stop).err(),
            Some(Failure::Stopped)
        );
    }
}
