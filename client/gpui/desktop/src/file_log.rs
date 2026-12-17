//! The app's log on disk, kept on every desktop install so a problem can be read back after it
//! happened from a packaged app that has no console, as the Electron app keeps its own
//! (`client/docs/architecture/desktop-log.md`). It never leaves the machine.
//!
//! Everything the console logger lets through is written here too, under one of four sources:
//! the app's views and their logic (`page`, warnings and errors alone, each with where it was
//! written, as the Electron app keeps its page's console), the browser helper's own lines
//! (`browser`), the capture helper's (`capture`, as the Electron app names them), and the rest
//! of the process and its libraries (`main`).
//!
//! Two files, `aspen.log` and `aspen.old.log`, of at most [`LOG_FILE_BYTES`] each ([`RollingLog`]).

use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Each of the two files' size limit.
pub const LOG_FILE_BYTES: u64 = 256 * 1024;
/// The most one entry may take; a longer one is cut short, so no one entry empties the log.
pub const ENTRY_BYTES: usize = 8 * 1024;

const CURRENT: &str = "aspen.log";
const PREVIOUS: &str = "aspen.old.log";

/// What a cut entry ends with.
const CUT_MARK: &str = " […]\n";

/// The crates whose records are the page's: the views and the logic beneath them, which the
/// Electron app runs in its page.
const PAGE_CRATES: [&str; 3] = ["aspen_gpui", "aspen_client_core", "aspen_client_markup"];

/// Who wrote a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Main,
    Page,
    Browser,
    Capture,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Main => "main",
            Source::Page => "page",
            Source::Browser => "browser",
            Source::Capture => "capture",
        }
    }

    fn of(target: &str) -> Source {
        if target == aspen_gpui::embed::LOG_TARGET {
            return Source::Browser;
        }
        if target == aspen_gpui::calls::capture::LOG_TARGET {
            return Source::Capture;
        }
        let krate = target.split("::").next().unwrap_or(target);
        if PAGE_CRATES.contains(&krate) {
            Source::Page
        } else {
            Source::Main
        }
    }
}

fn level_name(level: log::Level) -> &'static str {
    match level {
        log::Level::Error => "error",
        log::Level::Warn => "warn",
        log::Level::Info => "info",
        log::Level::Debug | log::Level::Trace => "debug",
    }
}

/// One entry as it is written: when (UTC, to the millisecond), who, how serious, and the text,
/// whose later lines are indented beneath the first, cut to [`ENTRY_BYTES`] on a character's
/// boundary, with the newline that ends it.
fn entry(at: chrono::DateTime<chrono::Utc>, source: &str, level: &str, text: &str) -> Vec<u8> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let body = text.split('\n').collect::<Vec<_>>().join("\n    ");
    let mut whole = format!(
        "{} {source} {level}: {body}\n",
        at.format("%Y-%m-%dT%H:%M:%S%.3fZ")
    );
    if whole.len() > ENTRY_BYTES {
        whole.truncate(whole.floor_char_boundary(ENTRY_BYTES - CUT_MARK.len()));
        whole.push_str(CUT_MARK);
    }
    whole.into_bytes()
}

/// The two files in a directory, written synchronously, so what was logged before a crash is on
/// disk. `aspen.log` takes entries until the next would carry it past the limit, when it becomes
/// `aspen.old.log` (replacing the one before) and a new `aspen.log` begins, so the two together
/// never hold more than twice the limit, and once it has rolled they hold at least the last
/// limit's worth, less one entry. A write that fails is told once on stderr and ends the file log
/// for this run; the console goes on as before.
pub struct RollingLog {
    directory: PathBuf,
    limit: u64,
    file: Option<File>,
    size: u64,
    failed: bool,
}

impl RollingLog {
    pub fn new(directory: PathBuf) -> RollingLog {
        RollingLog::with_limit(directory, LOG_FILE_BYTES)
    }

    fn with_limit(directory: PathBuf, limit: u64) -> RollingLog {
        RollingLog {
            directory,
            limit,
            file: None,
            size: 0,
            failed: false,
        }
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join(CURRENT)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if self.failed {
            return;
        }
        if let Err(error) = self.try_write(bytes) {
            self.failed = true;
            self.file = None;
            eprintln!(
                "the log file {} could not be written: {error}",
                self.path().display()
            );
        }
    }

    fn try_write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.file.is_none() {
            self.open()?;
        }
        let length = bytes.len() as u64;
        if self.size > 0 && self.size + length > self.limit {
            self.file = None;
            std::fs::rename(self.path(), self.directory.join(PREVIOUS))?;
            self.open()?;
        }
        self.file.as_mut().expect("opened above").write_all(bytes)?;
        self.size += length;
        Ok(())
    }

    fn open(&mut self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.directory)?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path())?;
        self.size = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }
}

/// Where the log is kept: `logs/` in the app's data directory, or on macOS, where a profile of
/// its own (`ASPEN_DESKTOP_USER_DATA`) is not given, the system's place for an app's logs.
pub fn directory(data_dir: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    if std::env::var_os(aspen_client_io::native_profile::PROFILE_VARIABLE).is_none()
        && let Some(home) = std::env::home_dir()
    {
        return home
            .join("Library/Logs")
            .join(aspen_client_io::native_profile::APP_NAME);
    }
    data_dir.join("logs")
}

/// The console's logger, with everything it lets through written to the file too.
struct Logger {
    console: env_logger::Logger,
    file: Option<Mutex<RollingLog>>,
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.console.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !self.console.matches(record) {
            return;
        }
        self.console.log(record);
        let Some(file) = &self.file else {
            return;
        };
        let source = Source::of(record.target());
        let text = match source {
            Source::Page if record.level() > log::Level::Warn => return,
            Source::Page => match (record.file(), record.line()) {
                (Some(file), Some(line)) => format!("{} ({file}:{line})", record.args()),
                _ => record.args().to_string(),
            },
            Source::Browser | Source::Capture => record.args().to_string(),
            Source::Main => format!("{}: {}", record.target(), record.args()),
        };
        let bytes = entry(
            chrono::Utc::now(),
            source.name(),
            level_name(record.level()),
            &text,
        );
        if let Ok(mut file) = file.lock() {
            file.write(&bytes);
        }
    }

    fn flush(&self) {
        self.console.flush();
    }
}

/// Starts logging to the console (as `RUST_LOG` says, `info` and above by default) and to the
/// log file in `directory`, or to the console alone without one, and writes the line naming the
/// app's version and where it runs. Called once, before anything is logged.
pub fn start(directory: Option<PathBuf>) {
    let console =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let level = console.filter();
    let logger = Logger {
        console,
        file: directory.map(|directory| Mutex::new(RollingLog::new(directory))),
    };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(level);
    }
    log::info!(
        "Aspen {} started: {} {} {}, GPUI {}",
        aspen_gpui::about::VERSION,
        std::env::consts::OS,
        os_release(),
        std::env::consts::ARCH,
        crate::shipped::SHIPPED.gpui,
    );
}

/// The release of the system the app runs on: the kernel's on Unix, the build of Windows.
#[cfg(unix)]
fn os_release() -> String {
    // SAFETY: `uname` fills the struct it is given, which is zeroed plain data.
    let mut name = unsafe { std::mem::zeroed::<libc::utsname>() };
    // SAFETY: `name` is a valid `utsname` to write.
    if unsafe { libc::uname(&mut name) } != 0 {
        return "unknown".to_owned();
    }
    // SAFETY: `uname` leaves `release` NUL-terminated.
    unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(windows)]
fn os_release() -> String {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: zeroed plain data, its size set before the call reads it.
    let mut info = unsafe { std::mem::zeroed::<OSVERSIONINFOW>() };
    info.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: `info` is a valid `OSVERSIONINFOW` of the size it says.
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return "unknown".to_owned();
    }
    format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    )
}

#[cfg(not(any(unix, windows)))]
fn os_release() -> String {
    "unknown".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    fn at() -> chrono::DateTime<chrono::Utc> {
        chrono::Utc
            .timestamp_millis_opt(1_765_029_807_418)
            .single()
            .expect("a valid instant")
    }

    #[test]
    fn an_entry_is_stamped_in_utc_to_the_millisecond() {
        let written = entry(at(), "main", "info", "started");
        assert_eq!(
            String::from_utf8(written).unwrap(),
            "2025-12-06T14:03:27.418Z main info: started\n"
        );
    }

    #[test]
    fn later_lines_are_indented() {
        let written = entry(at(), "page", "warn", "one\r\ntwo\rthree\nfour");
        assert_eq!(
            String::from_utf8(written).unwrap(),
            "2025-12-06T14:03:27.418Z page warn: one\n    two\n    three\n    four\n"
        );
    }

    #[test]
    fn a_long_entry_is_cut_on_a_character_boundary() {
        // Each "é" takes two bytes; the cut must not fall between them.
        let text = "é".repeat(ENTRY_BYTES);
        let written = entry(at(), "main", "info", &text);
        assert!(written.len() <= ENTRY_BYTES);
        let written = String::from_utf8(written).expect("cut on a boundary");
        assert!(written.ends_with(CUT_MARK));
        let mut exact = "x".repeat(ENTRY_BYTES);
        exact.truncate(ENTRY_BYTES - "2025-12-06T14:03:27.418Z main info: \n".len());
        assert_eq!(entry(at(), "main", "info", &exact).len(), ENTRY_BYTES);
    }

    #[test]
    fn sources_follow_the_target() {
        assert_eq!(Source::of("aspen_gpui::embed::helper"), Source::Page);
        assert_eq!(Source::of("aspen_client_core"), Source::Page);
        assert_eq!(Source::of(aspen_gpui::embed::LOG_TARGET), Source::Browser);
        assert_eq!(
            Source::of(aspen_gpui::calls::capture::LOG_TARGET),
            Source::Capture
        );
        assert_eq!(Source::of("aspen_desktop"), Source::Main);
        assert_eq!(Source::of("wgpu_core::device"), Source::Main);
        // A crate whose name begins like the page's is not the page's.
        assert_eq!(Source::of("aspen_gpuiish"), Source::Main);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aspen-file-log-{name}-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn size(path: &Path) -> u64 {
        std::fs::metadata(path).map_or(0, |metadata| metadata.len())
    }

    #[test]
    fn the_log_rolls_before_passing_its_limit() {
        let dir = scratch("roll");
        let mut log = RollingLog::with_limit(dir.clone(), 100);
        let line = [b'a'; 30];
        for _ in 0..3 {
            log.write(&line);
        }
        assert_eq!(size(&dir.join(CURRENT)), 90);
        assert!(!dir.join(PREVIOUS).exists());
        // The fourth would carry it to 120, past the limit, so it starts the next file.
        log.write(&line);
        assert_eq!(size(&dir.join(PREVIOUS)), 90);
        assert_eq!(size(&dir.join(CURRENT)), 30);
        // Rolling again replaces the old file, so the two never pass twice the limit.
        for _ in 0..4 {
            log.write(&line);
        }
        assert_eq!(size(&dir.join(PREVIOUS)), 90);
        assert_eq!(size(&dir.join(CURRENT)), 60);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_run_appends_and_counts_what_is_there() {
        let dir = scratch("append");
        RollingLog::with_limit(dir.clone(), 100).write(&[b'a'; 80]);
        let mut log = RollingLog::with_limit(dir.clone(), 100);
        log.write(&[b'b'; 30]);
        assert_eq!(size(&dir.join(PREVIOUS)), 80);
        assert_eq!(size(&dir.join(CURRENT)), 30);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_write_ends_the_file_log() {
        let dir = scratch("fail");
        // A file where the directory should be: nothing can be made inside it.
        std::fs::write(&dir, b"").unwrap();
        let mut log = RollingLog::new(dir.join("logs"));
        log.write(b"one\n");
        assert!(log.failed);
        log.write(b"two\n");
        assert!(log.failed);
        std::fs::remove_file(&dir).unwrap();
    }
}
