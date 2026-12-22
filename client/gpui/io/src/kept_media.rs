//! Files a deployment's storage serves as never changing at their address, kept in a directory
//! of this device's so that a picture already seen, in this run or an earlier one, is drawn with
//! no request: storage answers faces, icons, emoji, and previews with
//! `Cache-Control: public, max-age=31536000, immutable`, and only an answer that says so
//! ([`cache_control::kept_forever`]) is kept. A browser's own cache does this for the web build.
//!
//! A file is kept whole, under a name made from its address (the SHA-256 of the URL), its
//! address written at its head and compared whole when it is read, beside its `Content-Type`.
//! What is kept is bounded by [`KEPT_MEDIA_BYTES`] and [`KEPT_MEDIA_FILES`], the least recently
//! read let go first, its order kept across runs in each file's modification time; a file past
//! [`KEPT_FILE_MAX_BYTES`] is not kept. Addresses are of a deployment's storage, so one deployment
//! never reads another's, and an address is no secret a file's bytes would add to: anyone who
//! holds it may read what is at it. [`KeptMedia::forget`] empties the directory, which the app
//! does as an account signs out, so nothing it was shown stays on the device.
//!
//! Every touch of the directory runs on the runtime's threads for blocking work.

use crate::Io;
use aspen_client_core::net::cache_control::kept_forever;
use aspen_client_core::net::{Enough, MediaRead, MediaReader, Unanswered};
use futures::FutureExt;
use futures::future::LocalBoxFuture;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// The most bytes of files kept together. A face is a few kilobytes and a message's preview a few
/// hundred, so this holds every face and emoji a reader meets and the previews of their recent
/// channels.
pub const KEPT_MEDIA_BYTES: u64 = 256 << 20;
/// The most files kept, which bounds the directory's listing as the app starts.
pub const KEPT_MEDIA_FILES: usize = 20_000;
/// The largest file kept: one larger would let go of hundreds of faces to keep one picture.
pub const KEPT_FILE_MAX_BYTES: usize = 16 << 20;
/// How much of a kept file is handed to a read's [`Enough`] at a time, as a network read hands it
/// what has come.
const SERVED_PIECE_BYTES: usize = 64 << 10;
/// What a file being written is named with until it is whole.
const PARTIAL: &str = "partial";

/// What a kept file holds before its bytes, as one line of JSON.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    url: String,
    content_type: Option<String>,
    cache_control: Option<String>,
}

/// A file read from the directory.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    content_type: Option<String>,
    cache_control: Option<String>,
    body: Vec<u8>,
}

/// The directory and what it holds, as listed once and kept since.
struct Shelf {
    dir: PathBuf,
    /// [`KEPT_MEDIA_BYTES`], [`KEPT_MEDIA_FILES`], and [`KEPT_FILE_MAX_BYTES`], but in tests.
    max_bytes: u64,
    max_files: usize,
    max_file_bytes: usize,
    /// By file name, the least recently read first, with each file's size; `None` until the
    /// directory has been listed.
    files: Option<IndexMap<String, u64>>,
    bytes: u64,
    /// Counts [`Shelf::forget`]s, so a file read before one is not kept after it.
    generation: u64,
}

impl Shelf {
    fn new(dir: PathBuf) -> Shelf {
        Shelf {
            dir,
            max_bytes: KEPT_MEDIA_BYTES,
            max_files: KEPT_MEDIA_FILES,
            max_file_bytes: KEPT_FILE_MAX_BYTES,
            files: None,
            bytes: 0,
            generation: 0,
        }
    }

    /// What is kept, listing the directory the first time: its files by when each was last
    /// read, oldest first, with what a write cut short left removed.
    fn files(&mut self) -> &mut IndexMap<String, u64> {
        if self.files.is_none() {
            let mut listed: Vec<(SystemTime, String, u64)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&self.dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                        continue;
                    };
                    if path
                        .extension()
                        .is_some_and(|extension| extension == PARTIAL)
                    {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if let Ok(metadata) = entry.metadata()
                        && metadata.is_file()
                    {
                        let read_at = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                        listed.push((read_at, name.to_owned(), metadata.len()));
                    }
                }
            }
            listed.sort();
            self.bytes = listed.iter().map(|(_, _, bytes)| bytes).sum();
            self.files = Some(
                listed
                    .into_iter()
                    .map(|(_, name, bytes)| (name, bytes))
                    .collect(),
            );
            self.trim();
        }
        self.files.as_mut().expect("listed above")
    }

    /// The file kept for `url`, noting it as read now.
    fn take_out(&mut self, url: &str) -> Option<Found> {
        let name = file_name(url);
        let at = self.files().get_index_of(&name)?;
        let path = self.dir.join(&name);
        let found = std::fs::read(&path)
            .ok()
            .and_then(|kept| unpack(&kept, url));
        let files = self.files();
        match found {
            Some(found) => {
                let last = files.len() - 1;
                files.move_index(at, last);
                if let Ok(file) = std::fs::File::options().write(true).open(&path) {
                    let _ = file.set_modified(SystemTime::now());
                }
                Some(found)
            }
            // Gone, cut short, or of another address that shares its name: not kept.
            None => {
                self.remove(&name);
                None
            }
        }
    }

    /// Keeps `body`, read from `url` while the shelf was at `generation`, unless it has been
    /// emptied since.
    fn put(&mut self, url: &str, found: &Found, generation: u64) {
        if generation != self.generation || found.body.len() > self.max_file_bytes {
            return;
        }
        let head = Head {
            url: url.to_owned(),
            content_type: found.content_type.clone(),
            cache_control: found.cache_control.clone(),
        };
        let mut packed = serde_json::to_vec(&head).expect("strings serialize");
        packed.push(b'\n');
        packed.extend_from_slice(&found.body);
        let name = file_name(url);
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let path = self.dir.join(&name);
        if crate::native_profile::replace(&path, &packed).is_err() {
            let _ = std::fs::remove_file(path.with_extension(PARTIAL));
            return;
        }
        let replaced = self.files().shift_remove(&name).unwrap_or(0);
        self.bytes -= replaced;
        let size = packed.len() as u64;
        self.files().insert(name, size);
        self.bytes += size;
        self.trim();
    }

    /// Lets go of the least recently read files until what is kept is within its bounds.
    fn trim(&mut self) {
        loop {
            let files = self.files.as_ref().expect("trimmed once listed");
            if self.bytes <= self.max_bytes && files.len() <= self.max_files {
                return;
            }
            let Some(oldest) = files.first().map(|(name, _)| name.clone()) else {
                return;
            };
            self.remove(&oldest);
        }
    }

    fn remove(&mut self, name: &str) {
        let _ = std::fs::remove_file(self.dir.join(name));
        if let Some(bytes) = self
            .files
            .as_mut()
            .and_then(|files| files.shift_remove(name))
        {
            self.bytes -= bytes;
        }
    }

    /// Removes every file kept, and anything else in the directory, which is the shelf's alone.
    fn forget(&mut self) {
        self.generation += 1;
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        self.files = Some(IndexMap::new());
        self.bytes = 0;
    }
}

/// The name `url`'s file is kept under.
fn file_name(url: &str) -> String {
    Sha256::digest(url.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What `kept` holds, when it is the file of `url`.
fn unpack(kept: &[u8], url: &str) -> Option<Found> {
    let end = kept.iter().position(|byte| *byte == b'\n')?;
    let head: Head = serde_json::from_slice(&kept[..end]).ok()?;
    (head.url == url).then(|| Found {
        content_type: head.content_type,
        cache_control: head.cache_control,
        body: kept[end + 1..].to_vec(),
    })
}

/// A kept file as a read of `max_bytes` that stops once `enough` holds would have read it.
fn served(found: Found, max_bytes: usize, mut enough: Enough) -> MediaRead {
    let mut body = Vec::with_capacity(found.body.len().min(max_bytes));
    let mut complete = true;
    for piece in found.body.chunks(SERVED_PIECE_BYTES) {
        let room = max_bytes - body.len();
        body.extend_from_slice(&piece[..piece.len().min(room)]);
        if body.len() >= max_bytes || enough(&body) {
            complete = false;
            break;
        }
    }
    MediaRead {
        status: 200,
        content_type: found.content_type,
        cache_control: found.cache_control,
        body,
        complete,
    }
}

/// Reads files through `Io`, keeping those storage says never change in a directory and giving
/// them from there afterwards; see the module's documentation.
#[derive(Clone)]
pub struct KeptMedia {
    io: Io,
    shelf: Arc<Mutex<Shelf>>,
}

impl KeptMedia {
    /// Keeps files in `dir`, which is the cache's alone, made when first written to.
    pub fn new(io: Io, dir: PathBuf) -> KeptMedia {
        KeptMedia {
            io,
            shelf: Arc::new(Mutex::new(Shelf::new(dir))),
        }
    }

    /// Removes every file kept. Reads on their way as it is called keep nothing.
    pub fn forget(&self) -> impl Future<Output = ()> + 'static {
        let shelf = self.shelf.clone();
        let forgetting = self.io.blocking(move || lock(&shelf).forget());
        async move {
            forgetting.await;
        }
    }
}

fn lock(shelf: &Mutex<Shelf>) -> std::sync::MutexGuard<'_, Shelf> {
    // A panic while it was held leaves at worst a file listed that is gone, which reading it finds.
    shelf
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl MediaReader for KeptMedia {
    fn read_media(
        &self,
        url: String,
        max_bytes: usize,
        enough: Enough,
    ) -> LocalBoxFuture<'static, Result<MediaRead, Unanswered>> {
        let (io, shelf) = (self.io.clone(), self.shelf.clone());
        async move {
            let looking = {
                let (shelf, url) = (shelf.clone(), url.clone());
                io.blocking(move || {
                    let mut shelf = lock(&shelf);
                    (shelf.take_out(&url), shelf.generation)
                })
            };
            let (found, generation) = looking.await.unwrap_or((None, u64::MAX));
            if let Some(found) = found {
                return Ok(served(found, max_bytes, enough));
            }
            let read = io.read_media(url.clone(), max_bytes, enough).await?;
            let keep = read.status == 200
                && read.complete
                && read.body.len() <= KEPT_FILE_MAX_BYTES
                && read.cache_control.as_deref().is_some_and(kept_forever);
            if keep {
                let found = Found {
                    content_type: read.content_type.clone(),
                    cache_control: read.cache_control.clone(),
                    body: read.body.clone(),
                };
                // Written while the read is drawn; nothing waits for it.
                drop(
                    io.runtime
                        .spawn_blocking(move || lock(&shelf).put(&url, &found, generation)),
                );
            }
            Ok(read)
        }
        .boxed_local()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    /// Where a shelf of `dir` keeps `url`'s file.
    fn path_of(dir: &Path, url: &str) -> PathBuf {
        dir.join(file_name(url))
    }

    /// A shelf bounded at 1,300 bytes, 4 files, and 300 bytes a file.
    fn small(dir: &Path) -> Shelf {
        Shelf {
            max_bytes: 1_300,
            max_files: 4,
            max_file_bytes: 300,
            ..Shelf::new(dir.to_owned())
        }
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aspen-kept-media-{}", fastrand::u64(..)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn found(bytes: usize) -> Found {
        Found {
            content_type: Some("image/webp".into()),
            cache_control: Some("public, max-age=31536000, immutable".into()),
            body: vec![7; bytes],
        }
    }

    #[test]
    fn a_file_kept_is_read_back_by_the_next_run() {
        let dir = scratch();
        let mut shelf = Shelf::new(dir.clone());
        shelf.put("https://media.example/a", &found(10), 0);
        let mut next = Shelf::new(dir.clone());
        assert_eq!(next.take_out("https://media.example/a"), Some(found(10)));
        assert_eq!(next.take_out("https://media.example/b"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_of_another_address_under_the_same_name_is_not_given() {
        let dir = scratch();
        let mut shelf = Shelf::new(dir.clone());
        shelf.put("https://media.example/a", &found(10), 0);
        // As though two addresses' digests met: the head names the address kept.
        std::fs::rename(
            path_of(&dir, "https://media.example/a"),
            path_of(&dir, "https://media.example/b"),
        )
        .unwrap();
        let mut next = Shelf::new(dir.clone());
        assert_eq!(next.take_out("https://media.example/b"), None);
        assert!(!path_of(&dir, "https://media.example/b").exists(), "let go");
        assert_eq!(next.bytes, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_least_recently_read_go_first_once_past_the_bytes_kept() {
        let dir = scratch();
        let mut shelf = small(&dir);
        // Each file is its 300 bytes and a head of about a hundred: three fit within 1,300.
        for n in 0..3 {
            shelf.put(&format!("https://media.example/{n}"), &found(300), 0);
        }
        assert_eq!(shelf.files().len(), 3);
        assert!(shelf.take_out("https://media.example/0").is_some());
        shelf.put("https://media.example/over", &found(300), 0);
        assert!(shelf.bytes <= 1_300);
        assert!(
            shelf.take_out("https://media.example/0").is_some(),
            "read last"
        );
        assert!(
            shelf.take_out("https://media.example/1").is_none(),
            "read longest ago"
        );
        assert!(!path_of(&dir, "https://media.example/1").exists());
        assert!(shelf.take_out("https://media.example/2").is_some());
        assert!(shelf.take_out("https://media.example/over").is_some());
        // The next run lists the files by when each was last read.
        let mut next = small(&dir);
        assert_eq!(next.files().len(), 3);
        assert_eq!(next.bytes, shelf.bytes);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_files_kept_are_bounded_in_number_too() {
        let dir = scratch();
        let mut shelf = small(&dir);
        for n in 0..5 {
            shelf.put(&format!("https://media.example/{n}"), &found(1), 0);
        }
        assert_eq!(shelf.files().len(), 4);
        assert!(shelf.take_out("https://media.example/0").is_none());
        assert!(shelf.take_out("https://media.example/4").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_past_the_largest_kept_is_not_kept() {
        let dir = scratch();
        let mut shelf = small(&dir);
        shelf.put("https://media.example/large", &found(301), 0);
        shelf.put("https://media.example/edge", &found(300), 0);
        assert!(shelf.take_out("https://media.example/large").is_none());
        assert!(shelf.take_out("https://media.example/edge").is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_shelf_is_bounded_as_the_constants_say() {
        let shelf = Shelf::new(PathBuf::from("unused"));
        assert_eq!(
            (shelf.max_bytes, shelf.max_files, shelf.max_file_bytes),
            (KEPT_MEDIA_BYTES, KEPT_MEDIA_FILES, KEPT_FILE_MAX_BYTES)
        );
    }

    #[test]
    fn forgetting_empties_the_directory_and_keeps_nothing_read_before() {
        let dir = scratch();
        let mut shelf = Shelf::new(dir.clone());
        shelf.put("https://media.example/a", &found(10), 0);
        let before = shelf.generation;
        shelf.forget();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        assert!(shelf.take_out("https://media.example/a").is_none());
        // A read that began before the sign-out lands after it.
        shelf.put("https://media.example/b", &found(10), before);
        assert!(shelf.take_out("https://media.example/b").is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_write_cut_short_left_is_removed_as_the_directory_is_listed() {
        let dir = scratch();
        std::fs::write(dir.join("abc.partial"), b"half").unwrap();
        let mut shelf = Shelf::new(dir.clone());
        assert!(shelf.files().is_empty());
        assert!(!dir.join("abc.partial").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_kept_file_is_given_as_a_read_that_stops_would_give_it() {
        let whole = served(found(200_000), usize::MAX, Box::new(|_| false));
        assert!(whole.complete);
        assert_eq!(whole.body.len(), 200_000);
        let limited = served(found(200_000), 100_000, Box::new(|_| false));
        assert!(!limited.complete);
        assert_eq!(limited.body.len(), 100_000);
        let enough = served(
            found(200_000),
            usize::MAX,
            Box::new(|body| !body.is_empty()),
        );
        assert!(!enough.complete);
        assert_eq!(enough.body.len(), SERVED_PIECE_BYTES);
    }
}
