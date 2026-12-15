//! How the app's allocator is set up, here in the program, so the libraries it links stay free to be
//! used with any allocator.
//!
//! The app allocates through the platform's `malloc`. glibc's gives a block of 128 KiB or more a
//! mapping of its own, returned to the system when the block is freed, but raises that threshold
//! each time such a block is freed, up to 32 MiB. Past that, decoded pictures (a few hundred KiB to
//! tens of MiB each) are carved from its heaps, and what they leave when let go stays with the
//! process. Reading back through a channel of pictures, the app held about 830 MB with the
//! threshold rising and 440 MB with it fixed. mimalloc and jemalloc, each tried as the global
//! allocator instead, held as much as the rising threshold, and more at rest (about 220 and 490 MB
//! in a channel of text, against 170), since each keeps freed spans for reuse.
//!
//! Windows', macOS's, and Android's allocators give blocks of this size back to the system on
//! their own; nothing is set there.

/// Fixes glibc's threshold for mapping a block on its own at 128 KiB, the value it starts at.
/// Called at the start of `main`, before any other thread is started.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn tune() {
    const MMAP_THRESHOLD: libc::c_int = 128 << 10;
    // SAFETY: `mallopt` sets one of glibc's allocator parameters, under the allocator's own lock.
    if unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, MMAP_THRESHOLD) } != 1 {
        log::warn!("glibc did not take the threshold for mapping large blocks on their own");
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn tune() {}
