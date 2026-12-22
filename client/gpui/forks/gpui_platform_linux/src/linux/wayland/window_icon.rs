//! Aspen fork: a toplevel's icon on Wayland, given as pixels over xdg-toplevel-icon-v1, as X11 is
//! given `_NET_WM_ICON` (`WindowParams::icon`). A compositor without the protocol finds the icon
//! by the window's app id instead, in the launcher entry of that name.

use std::io::Write as _;
use std::os::fd::{AsFd as _, FromRawFd as _, OwnedFd};

use wayland_client::protocol::{wl_buffer, wl_shm};
use wayland_protocols::xdg::shell::client::xdg_toplevel;
use wayland_protocols::xdg::toplevel_icon::v1::client::{
    xdg_toplevel_icon_manager_v1::XdgToplevelIconManagerV1, xdg_toplevel_icon_v1::XdgToplevelIconV1,
};

use crate::linux::Globals;

/// An icon made once for a toplevel and given to it each time it maps: an unmapped toplevel
/// forgets it with its other attributes (`WaylandXdgSurfaceState::give_attributes`). The icon is
/// immutable once given, so the same one is given again, and its buffer is kept for as long as it
/// is, as the protocol asks.
pub(crate) struct WindowIcon {
    manager: XdgToplevelIconManagerV1,
    icon: XdgToplevelIconV1,
    buffer: wl_buffer::WlBuffer,
}

impl WindowIcon {
    /// The icon of `rgba`, `width` by `height` pixels of 8-bit red, green, blue, and straight
    /// alpha, row by row, as `WindowParams::icon` holds them; `None` where the compositor lacks
    /// the protocol, and where the image is not square or its pixels cannot be shared, which is
    /// logged.
    pub(crate) fn new(
        width: u32,
        height: u32,
        rgba: &[u8],
        globals: &Globals,
    ) -> Option<WindowIcon> {
        let manager = globals.toplevel_icon_manager.clone()?;
        if width != height || width == 0 {
            log::warn!("a window's icon must be square, not {width}x{height}; it has none");
            return None;
        }
        let side = i32::try_from(width).ok()?;
        let stride = side.checked_mul(4)?;
        let pixels = argb_premultiplied(rgba);
        let size = i32::try_from(pixels.len()).ok()?;
        let shared = match shared_memory(&pixels) {
            Ok(shared) => shared,
            Err(error) => {
                log::error!("a window's icon could not be shared with the compositor: {error}");
                return None;
            }
        };
        let pool = globals
            .shm
            .create_pool(shared.as_fd(), size, &globals.qh, ());
        let buffer = pool.create_buffer(
            0,
            side,
            side,
            stride,
            wl_shm::Format::Argb8888,
            &globals.qh,
            (),
        );
        // The buffer keeps the memory it was made from.
        pool.destroy();
        let icon = manager.create_icon(&globals.qh, ());
        icon.add_buffer(&buffer, 1);
        Some(WindowIcon {
            manager,
            icon,
            buffer,
        })
    }

    /// Gives `toplevel` the icon, from its next commit.
    pub(crate) fn give(&self, toplevel: &xdg_toplevel::XdgToplevel) {
        self.manager.set_icon(toplevel, Some(&self.icon));
    }
}

impl Drop for WindowIcon {
    fn drop(&mut self) {
        self.icon.destroy();
        self.buffer.destroy();
    }
}

/// RGBA pixels as `wl_shm`'s ARGB8888: each a little-endian 32-bit word, so blue's byte first,
/// with the colour premultiplied by its alpha, as Wayland's buffers are.
fn argb_premultiplied(rgba: &[u8]) -> Vec<u8> {
    rgba.chunks_exact(4)
        .flat_map(|pixel| {
            let [r, g, b, a] = [pixel[0], pixel[1], pixel[2], pixel[3]];
            let times_alpha = |channel: u8| ((u16::from(channel) * u16::from(a) + 127) / 255) as u8;
            [times_alpha(b), times_alpha(g), times_alpha(r), a]
        })
        .collect()
}

/// Memory holding `bytes`, which the compositor maps.
fn shared_memory(bytes: &[u8]) -> std::io::Result<OwnedFd> {
    // SAFETY: the name is a NUL-terminated string, and the flags are memfd_create's own.
    let fd = unsafe { libc::memfd_create(c"gpui-window-icon".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `fd` was just made, and nothing else owns it.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut file = std::fs::File::from(owned);
    file.write_all(bytes)?;
    Ok(OwnedFd::from(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pixels_as_premultiplied_little_endian_argb() {
        assert_eq!(
            argb_premultiplied(&[255, 128, 0, 255, 255, 128, 0, 128]),
            [0, 128, 255, 255, 0, 64, 128, 128]
        );
    }

    #[test]
    fn shares_what_it_is_given() {
        use std::io::{Read as _, Seek as _};
        let mut file = std::fs::File::from(shared_memory(b"icon").expect("shared"));
        file.rewind().expect("rewound");
        let mut read = Vec::new();
        file.read_to_end(&mut read).expect("read");
        assert_eq!(read, b"icon");
    }
}
