//! The process's standard input and output, taken for the protocol alone, and the directory CEF
//! keeps its own state in for one run.

use std::fs::File;
use std::io;
use std::path::PathBuf;

/// Takes the app's ends of the protocol: the process's standard input and output, moved to
/// descriptors that no child inherits. Descriptor 1 then writes to standard error and descriptor 0
/// reads nothing, so whatever Chromium, its subprocesses, or a library prints goes where the app
/// passes logs, never into the stream of messages, and nothing else reads the app's commands.
#[cfg(unix)]
pub fn take() -> io::Result<(File, File)> {
    use std::os::fd::FromRawFd;

    fn check(result: libc::c_int) -> io::Result<libc::c_int> {
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result)
        }
    }

    // SAFETY: each call is on descriptors this process owns; the two duplicates are owned by the
    // `File`s made from them and by nothing else.
    unsafe {
        let input = check(libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 3))?;
        let output = check(libc::fcntl(libc::STDOUT_FILENO, libc::F_DUPFD_CLOEXEC, 3))?;
        let input = File::from_raw_fd(input);
        let output = File::from_raw_fd(output);
        check(libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO))?;
        let nothing = check(libc::open(
            c"/dev/null".as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC,
        ))?;
        check(libc::dup2(nothing, libc::STDIN_FILENO))?;
        libc::close(nothing);
        Ok((input, output))
    }
}

/// Takes the app's ends of the protocol. Chromium on Windows starts its subprocesses with only the
/// handles it names, so they inherit neither; the standard output handle is pointed at standard
/// error so that nothing this process prints reaches the stream.
#[cfg(windows)]
pub fn take() -> io::Result<(File, File)> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };

    // SAFETY: the standard handles belong to this process; each is owned from here by one
    // `OwnedHandle`, and the process's own slots are pointed elsewhere before that one is used.
    unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE);
        let output = GetStdHandle(STD_OUTPUT_HANDLE);
        let error = GetStdHandle(STD_ERROR_HANDLE);
        if SetStdHandle(STD_OUTPUT_HANDLE, error) == 0
            || SetStdHandle(STD_INPUT_HANDLE, std::ptr::null_mut()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let input = File::from(OwnedHandle::from_raw_handle(input));
        let output = File::from(OwnedHandle::from_raw_handle(output));
        Ok((input, output))
    }
}

/// The directory CEF keeps its own state in (`root_cache_path`), made for this run alone, so two
/// helpers never share one, and removed when the run ends. Pages keep nothing in it: their
/// request contexts are in memory.
pub struct Profile(PathBuf);

impl Profile {
    /// Makes the directory, readable by this user alone, saying on standard error why not.
    pub fn create() -> Option<Profile> {
        sweep();
        let path = std::env::temp_dir().join(format!("aspen-browser-{}", std::process::id()));
        // CEF takes the path as text; one it could not be given would leave it to choose its own
        // place, in the user's configuration.
        if path.to_str().is_none() {
            eprintln!("aspen-browser: the temporary directory's path is not text");
            return None;
        }
        // A directory a helper of the same process id left behind holds nothing of this run's.
        let _ = std::fs::remove_dir_all(&path);
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => Some(Profile(path)),
            Err(error) => {
                eprintln!(
                    "aspen-browser: its directory {} could not be made: {error}",
                    path.display()
                );
                None
            }
        }
    }

    pub fn path(&self) -> &str {
        self.0.to_str().expect("made only for a path that is text")
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!(
                "aspen-browser: its directory {} could not be removed: {error}",
                self.0.display()
            );
        }
    }
}

/// Removes the directories of helpers that ended without removing their own (killed, or crashed):
/// each is named for its helper's process id, and one whose process is gone is no one's.
fn sweep() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix("aspen-browser-"))
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if !running(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(unix)]
fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks whether the process exists.
    let answered = unsafe { libc::kill(pid, 0) };
    // A process this user may not signal exists too.
    answered == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Not asked on Windows, where a directory is taken for a running helper's and left alone.
#[cfg(windows)]
fn running(_pid: u32) -> bool {
    true
}
