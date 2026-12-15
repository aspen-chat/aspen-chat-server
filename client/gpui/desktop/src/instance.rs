//! One instance of the app runs at a time on a desktop, as the Electron app does (`appLinks.ts`
//! in the desktop package): a launch while one runs hands it the `aspen://app/…` link on its
//! command line, or asks it to come to the front when it carries none, and quits. GPUI hands
//! macOS's open-URL events over itself; Linux and Windows hand a link to a new process, which is
//! what reaches the running one here.
//!
//! The instances meet at a local socket named after the app's data directory, which is the
//! user's own: on Unix a socket file in a directory only its owner may enter, on Windows a named
//! pipe, whose default access lets only its creator, administrators, and the system write to it.
//! Another user who made a pipe of that name first on a shared Windows machine would be handed
//! the links of this user's launches.

use crate::Handed;
use futures::channel::mpsc::UnboundedSender;
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::Duration;

/// The most bytes a link takes in UTF-8, whose characters take at most three bytes for each
/// UTF-16 code unit the limit counts; a longer message is not a link.
const MAX_MESSAGE_BYTES: usize = 3 * aspen_gpui::APP_LINK_MAX_CHARS;

/// How long a launch handing over its link has to send it.
const SEND_WITHIN: Duration = Duration::from_secs(2);

/// Whether this launch is the app's one instance.
pub enum Claim {
    /// It is, and what later launches hand it arrives on the channel given to [`claim`].
    First,
    /// Another instance runs and has been handed this launch's link; this one quits.
    Handed,
    /// The instances could not meet (a socket directory the system refuses, a path too long for
    /// a socket): this one runs on its own, as several may.
    Alone,
}

/// Claims the app's one instance for this launch, whose command line carried `link`, the
/// instances meeting in `data_dir`. When it is the first, what later launches hand over is sent
/// on `handed` from a thread of its own for as long as the app runs.
pub fn claim(data_dir: &Path, link: Option<&str>, handed: UnboundedSender<Handed>) -> Claim {
    let name = match meeting(data_dir) {
        Ok(name) => name,
        Err(error) => {
            log::warn!("running without handing links between launches: {error}");
            return Claim::Alone;
        }
    };
    // A second try is made only after finding nothing listening at the name, which an instance
    // that crashed leaves behind on Unix.
    for overwrite in [false, true] {
        let listening = ListenerOptions::new()
            .name(name.borrow())
            .try_overwrite(overwrite)
            .create_sync();
        match listening {
            Ok(listener) => {
                std::thread::spawn(move || listen(&listener, &handed));
                return Claim::First;
            }
            Err(error) if error.kind() == ErrorKind::AddrInUse => {
                match Stream::connect(name.borrow()) {
                    Ok(stream) => return hand_over(stream, link),
                    Err(error) => log::info!("no instance answered at its socket: {error}"),
                }
            }
            Err(error) => {
                log::warn!("running without handing links between launches: {error}");
                return Claim::Alone;
            }
        }
    }
    Claim::Alone
}

fn hand_over(mut stream: Stream, link: Option<&str>) -> Claim {
    let _ = stream.set_send_timeout(Some(SEND_WITHIN));
    match stream.write_all(link.unwrap_or_default().as_bytes()) {
        Ok(()) => Claim::Handed,
        Err(error) => {
            log::warn!("handing a link to the running instance: {error}");
            Claim::Alone
        }
    }
}

/// Takes what each later launch hands over, one at a time; one that sends nothing within
/// [`SEND_WITHIN`] or more than a link holds is passed over.
fn listen(listener: &interprocess::local_socket::Listener, handed: &UnboundedSender<Handed>) {
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(stream) => stream,
            Err(error) => {
                log::warn!("taking a launch's link: {error}");
                continue;
            }
        };
        let _ = stream.set_recv_timeout(Some(SEND_WITHIN));
        let mut message = Vec::new();
        if let Err(error) = (&mut stream)
            .take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut message)
        {
            log::warn!("reading a launch's link: {error}");
            continue;
        }
        let link = match String::from_utf8(message) {
            Ok(message) if message.is_empty() => None,
            Ok(message) => match aspen_gpui::app_link(&message) {
                Some(link) => Some(link.to_owned()),
                None => {
                    log::info!("a launch handed over something that is not a link to the app");
                    continue;
                }
            },
            Err(_) => continue,
        };
        if handed.unbounded_send(link).is_err() {
            return;
        }
    }
}

/// Where the instances meet: a socket in `data_dir` on Unix, a pipe named after it on Windows.
#[cfg(unix)]
fn meeting(data_dir: &Path) -> std::io::Result<Name<'static>> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = data_dir.join("instance");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    // A directory made before, under another umask or by hand, is closed to others too; one
    // the user does not own refuses the change.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    dir.join("links")
        .into_os_string()
        .to_fs_name::<interprocess::local_socket::GenericFilePath>()
}

#[cfg(windows)]
fn meeting(data_dir: &Path) -> std::io::Result<Name<'static>> {
    let named: String = data_dir
        .to_string_lossy()
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    format!("aspen-gpui{named}").to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

#[cfg(test)]
mod tests {
    use super::{Claim, claim};
    use futures::StreamExt as _;
    use futures::channel::mpsc;
    use futures::executor::block_on;
    use std::path::PathBuf;

    /// A data directory of the test's own, gone afterwards.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let dir = std::env::temp_dir().join(format!("aspen-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_later_launch_hands_its_link_to_the_first_and_quits() {
        let dir = Dir::new("instance");
        let (first, mut arriving) = mpsc::unbounded();
        assert!(matches!(claim(&dir.0, None, first), Claim::First));
        let (later, _) = mpsc::unbounded();
        let link = "aspen://app/invite/abc";
        assert!(matches!(claim(&dir.0, Some(link), later), Claim::Handed));
        assert_eq!(block_on(arriving.next()), Some(Some(link.to_owned())));
        let (bare, _) = mpsc::unbounded();
        assert!(matches!(claim(&dir.0, None, bare), Claim::Handed));
        assert_eq!(block_on(arriving.next()), Some(None));
        // What is no link to the app is passed over, and the next launch is still heard.
        let (other, _) = mpsc::unbounded();
        assert!(matches!(
            claim(&dir.0, Some("https://chat.example/invite/abc"), other),
            Claim::Handed
        ));
        let (after, _) = mpsc::unbounded();
        assert!(matches!(claim(&dir.0, Some(link), after), Claim::Handed));
        assert_eq!(block_on(arriving.next()), Some(Some(link.to_owned())));
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_left_by_an_instance_that_ended_is_claimed_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("instance-left");
        let socket = dir.0.join("instance").join("links");
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        // A socket nothing listens at, as a crash leaves one.
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        let (first, _) = mpsc::unbounded();
        assert!(matches!(claim(&dir.0, None, first), Claim::First));
        let mode = std::fs::metadata(socket.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
