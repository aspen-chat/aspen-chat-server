//! The process's standard input and output, taken for the protocol alone, and the directory CEF
//! keeps its own state in for one run.

use std::fs::{DirEntry, File};
use std::io;
use std::path::Path;

use tempfile::TempDir;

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

/// What every helper's directory is called, before the part that is its own.
const DIRECTORY: &str = "aspen-browser-";

/// The file in a helper's directory that the helper holds locked for as long as it runs.
const LOCK: &str = "lock";

/// The directory CEF keeps its own state in (`root_cache_path`), made for this run alone, so two
/// helpers never share one, and removed when the run ends. Pages keep nothing in it: their
/// request contexts are in memory.
///
/// Neither its name nor whether its run is over is told by a process id: helpers in two sandboxes
/// of one Flatpak share a temporary directory and have the same few ids, each in a namespace of its
/// own. The name is random, and the run holds a lock the system gives up for it however it ends.
pub struct Profile {
    // Given up before the directory is removed, as the fields drop in this order: Windows removes
    // no directory that holds an open file.
    lock: File,
    directory: TempDir,
}

impl Profile {
    /// Makes the directory, readable by this user alone, saying on standard error why not.
    pub fn create() -> Option<Profile> {
        let parent = std::env::temp_dir();
        sweep(&parent);
        match Profile::create_in(&parent) {
            Ok(profile) => Some(profile),
            Err(error) => {
                eprintln!(
                    "aspen-browser: its directory could not be made in {}: {error}",
                    parent.display()
                );
                None
            }
        }
    }

    fn create_in(parent: &Path) -> io::Result<Profile> {
        let directory = tempfile::Builder::new()
            .prefix(DIRECTORY)
            .tempdir_in(parent)?;
        // CEF takes the path as text; one it could not be given would leave it to choose its own
        // place, in the user's configuration.
        if directory.path().to_str().is_none() {
            return Err(io::Error::other("its path is not text"));
        }
        // Locked before it has the name `sweep` looks for, so a helper that is starting is never
        // taken for one that ended.
        let unnamed = directory.path().join("lock.new");
        let lock = File::create_new(&unnamed)?;
        lock.try_lock()?;
        std::fs::rename(&unnamed, directory.path().join(LOCK))?;
        Ok(Profile { directory, lock })
    }

    pub fn path(&self) -> &str {
        let path = self.directory.path().to_str();
        path.expect("made only for a path that is text")
    }

    /// Removes the directory, saying on standard error why it could not be.
    pub fn remove(self) {
        drop(self.lock);
        let path = self.directory.path().to_owned();
        match self.directory.close() {
            // Another helper's sweep can come first once the lock is given up.
            Err(error) if error.kind() != io::ErrorKind::NotFound => eprintln!(
                "aspen-browser: its directory {} could not be removed: {error}",
                path.display()
            ),
            _ => {}
        }
    }
}

/// Removes the directories in `parent` of helpers that ended without removing their own (killed,
/// or crashed): those whose lock no one holds.
fn sweep(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let named = name
            .to_str()
            .is_some_and(|name| name.starts_with(DIRECTORY));
        if named && ours(&entry) && ended(&entry.path()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether the directory's helper has ended. One without a lock is of a helper still starting.
fn ended(directory: &Path) -> bool {
    File::open(directory.join(LOCK)).is_ok_and(|lock| lock.try_lock().is_ok())
}

/// Whether an entry is a directory of this user's. The temporary directory can be everyone's, and
/// opening what someone else put there can wait for ever (a pipe).
fn ours(entry: &DirEntry) -> bool {
    let Ok(metadata) = entry.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: asks for this process's user and nothing else.
        if metadata.uid() != unsafe { libc::geteuid() } {
            return false;
        }
    }
    metadata.is_dir()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Two helpers run at once, the second sweeping as it starts, then one ends without removing
    /// its directory. All are of one process id here, as helpers in two Flatpak sandboxes can be.
    #[test]
    fn a_sweep_removes_only_the_directories_of_helpers_that_ended() {
        let parent = tempfile::tempdir().unwrap();
        let first = Profile::create_in(parent.path()).unwrap();
        sweep(parent.path());
        let second = Profile::create_in(parent.path()).unwrap();
        assert_ne!(first.path(), second.path());
        sweep(parent.path());
        assert!(Path::new(first.path()).is_dir());
        assert!(Path::new(second.path()).is_dir());

        let killed = PathBuf::from(first.path());
        let Profile { directory, lock } = first;
        // The directory stays and the lock goes, as when the process is killed.
        let _ = directory.keep();
        drop(lock);
        std::fs::write(killed.join("state"), "left behind").unwrap();
        let starting = parent.path().join("aspen-browser-starting");
        std::fs::create_dir(&starting).unwrap();
        sweep(parent.path());
        assert!(!killed.exists());
        assert!(starting.is_dir());

        let path = PathBuf::from(second.path());
        assert!(path.is_dir());
        second.remove();
        assert!(!path.exists());
    }
}
