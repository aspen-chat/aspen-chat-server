//! One instance of the app runs at a time on a desktop, as the Electron app does (`appLinks.ts`
//! in the desktop package): a launch while one runs hands it the `aspen://app/…` link on its
//! command line, or asks it to come to the front when it carries none, and quits. GPUI hands
//! macOS's open-URL events over itself; Linux and Windows hand a link to a new process, which is
//! what reaches the running one here.
//!
//! The instances meet at a local socket made for the user alone, and a launch hands its link
//! over only once it knows the instance at the other end is the user's; where it cannot tell, it
//! runs on its own rather than hand anything over:
//!
//! - On Unix the socket is a file in `instance/` inside the app's data directory. That directory
//!   is checked to be the user's own and closed to everyone else (0700) before the socket is made
//!   or connected to, so no one else can make or reach a socket there.
//! - On Windows it is a named pipe named after the user's SID and Remote Desktop session. It is
//!   made as the first instance of that name (`FILE_FLAG_FIRST_PIPE_INSTANCE`), with a security
//!   descriptor letting only the user's SID reach it. Another user can still make a pipe of that
//!   name first, since names are not owned; so before handing anything over, a launch reads the
//!   user its pipe's server runs as (`GetNamedPipeServerProcessId`, then that process's token)
//!   and hands over nothing unless it is this user.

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
    /// The instances could not meet (a socket directory that is not the user's own, a path too
    /// long for a socket, a pipe held by another user): this one runs on its own, as several
    /// may.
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
        match listener(name.borrow(), overwrite) {
            Ok(listener) => {
                std::thread::spawn(move || listen(&listener, &handed));
                return Claim::First;
            }
            Err(error) if taken(&error) => match Stream::connect(name.borrow()) {
                Ok(stream) => {
                    return match held_by_this_user(&stream) {
                        Ok(true) => hand_over(stream, link),
                        Ok(false) => {
                            log::warn!(
                                "another user holds the instance socket; running without handing \
                                 links between launches"
                            );
                            Claim::Alone
                        }
                        Err(error) => {
                            log::warn!(
                                "could not tell whose the instance socket is, so running without \
                                 handing links between launches: {error}"
                            );
                            Claim::Alone
                        }
                    };
                }
                Err(error) => log::info!("no instance answered at its socket: {error}"),
            },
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

/// Whether `error`, from making the listener, says a socket of the name is there already.
fn taken(error: &std::io::Error) -> bool {
    match error.kind() {
        ErrorKind::AddrInUse => true,
        // `FILE_FLAG_FIRST_PIPE_INSTANCE` refuses with `ERROR_ACCESS_DENIED` when a pipe of the
        // name exists, whoever made it.
        ErrorKind::PermissionDenied => cfg!(windows),
        _ => false,
    }
}

/// Where the instances meet: a socket in `data_dir`, once that is checked to be the user's own
/// and closed to others.
#[cfg(unix)]
fn meeting(data_dir: &Path) -> std::io::Result<Name<'static>> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let dir = data_dir.join("instance");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    // A directory made before, under another umask or by hand, is closed to others too.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let made = std::fs::symlink_metadata(&dir)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !made.is_dir() || made.uid() != me || made.mode() & 0o777 != 0o700 {
        return Err(std::io::Error::new(
            ErrorKind::PermissionDenied,
            format!("{} is not this user's alone", dir.display()),
        ));
    }
    dir.join("links")
        .into_os_string()
        .to_fs_name::<interprocess::local_socket::GenericFilePath>()
}

/// Where the instances meet: a pipe named after the user and their session, which takes no
/// directory.
#[cfg(windows)]
fn meeting(_: &Path) -> std::io::Result<Name<'static>> {
    let name = format!("aspen-gpui-{}-{}", user::current()?, user::session()?);
    name.to_ns_name::<interprocess::local_socket::GenericNamespaced>()
}

#[cfg(unix)]
fn listener(
    name: Name<'_>,
    overwrite: bool,
) -> std::io::Result<interprocess::local_socket::Listener> {
    ListenerOptions::new()
        .name(name)
        .try_overwrite(overwrite)
        .create_sync()
}

/// A listener only this user can reach, made as the first pipe of its name.
#[cfg(windows)]
fn listener(name: Name<'_>, _: bool) -> std::io::Result<interprocess::local_socket::Listener> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt as _;
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    // A protected DACL granting everything to this user's SID and nothing to anyone else.
    let sddl = format!("D:P(A;;GA;;;{})", user::current()?);
    let sddl = widestring::U16CString::from_str(sddl)
        .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?;
    // interprocess makes the first instance with `FILE_FLAG_FIRST_PIPE_INSTANCE`.
    ListenerOptions::new()
        .name(name)
        .security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
        .create_sync()
}

/// Whether the instance at the other end of `stream` is this user's. On Unix, only this user
/// can have made a socket in the directory [`meeting`] checked.
#[cfg(unix)]
fn held_by_this_user(_: &Stream) -> std::io::Result<bool> {
    Ok(true)
}

#[cfg(windows)]
fn held_by_this_user(stream: &Stream) -> std::io::Result<bool> {
    use std::os::windows::io::AsHandle as _;
    let Stream::NamedPipe(pipe) = stream;
    Ok(user::server_of(pipe.as_handle())? == user::current()?)
}

/// Who a process runs as, by the Win32 calls that say so.
#[cfg(windows)]
mod user {
    use std::io;
    use std::os::windows::io::{AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
    use windows_sys::Win32::Foundation::{HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// The SID, in its string form (`S-1-5-21-…`), of the user this process runs as.
    pub fn current() -> io::Result<String> {
        // SAFETY: GetCurrentProcess returns a pseudo handle, which needs no closing.
        sid_of(unsafe { GetCurrentProcess() })
    }

    /// This process's Remote Desktop session, so a user signed in twice keeps two instances.
    pub fn session() -> io::Result<u32> {
        let mut session = 0;
        // SAFETY: `session` is a u32 the call writes.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(session)
    }

    /// The SID of the user the process at the server end of `pipe` runs as.
    pub fn server_of(pipe: BorrowedHandle<'_>) -> io::Result<String> {
        let mut pid = 0;
        // SAFETY: `pipe` is an open pipe handle for as long as the call; `pid` is a u32 it writes.
        if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess has no preconditions; its handle, checked, is owned from here.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `process` is a handle this function opened and nothing else closes.
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        sid_of(process.as_raw_handle())
    }

    fn sid_of(process: HANDLE) -> io::Result<String> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is open for as long as the call; `token` is a handle it writes.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `token` is a handle this function opened and nothing else closes.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        // A TOKEN_USER and the SID it points to, which the call writes after it; a SID takes at
        // most 68 bytes. `u64`s keep the buffer aligned for TOKEN_USER.
        let mut buffer = [0_u64; 32];
        let mut written = 0;
        // SAFETY: the buffer is as long as said and aligned for TOKEN_USER.
        let read = unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                std::mem::size_of_val(&buffer) as u32,
                &mut written,
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call wrote a TOKEN_USER at the buffer's start.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: the SID is the one the token's TOKEN_USER points to, inside `buffer`.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call wrote a string ending in a nul, which LocalFree releases once copied.
        let sid = unsafe {
            let length = (0..).take_while(|&at| *text.add(at) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            sid
        };
        Ok(sid)
    }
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
        // A process another test is starting holds a copy of the listener until it runs its own
        // program, and the socket answers until then.
        while std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            std::thread::yield_now();
        }
        assert!(socket.exists());
        let (first, _) = mpsc::unbounded();
        assert!(matches!(claim(&dir.0, None, first), Claim::First));
        let mode = std::fs::metadata(socket.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_directory_that_is_not_the_users_own_is_not_met_at() {
        let dir = Dir::new("instance-elsewhere");
        let elsewhere = dir.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        // Another's directory put in its place, as a link into it.
        std::os::unix::fs::symlink(&elsewhere, dir.0.join("instance")).unwrap();
        let (first, _) = mpsc::unbounded();
        assert!(matches!(
            claim(&dir.0, Some("aspen://app/invite/abc"), first),
            Claim::Alone
        ));
        assert!(!elsewhere.join("links").exists());
    }
}
