//! The display a captured window is on, as Windows sets it up: whether it shows HDR, and the
//! brightness it gives SDR content there ("SDR content brightness"), read from the display
//! configuration (`QueryDisplayConfig`, `DisplayConfigGetDeviceInfo`), and the brightest it
//! shows, read from DXGI (`IDXGIOutput6::GetDesc1`).
//!
//! On an HDR display, Windows.Graphics.Capture hands libobs a window in scRGB, where SDR white
//! sits at that brightness, and libobs brings it back to the SDR picture by dividing by its own
//! SDR white level (`obs_set_video_levels`). The two must agree, or the picture is too bright or
//! too dim; left unset, libobs's level is zero, and the picture is black.

use std::ffi::c_void;
use std::mem::size_of;

/// The SDR white level when the window's display cannot be read: OBS Studio's own default.
pub(super) const FALLBACK_SDR_WHITE_NITS: f32 = 300.0;

const MONITOR_DEFAULTTONEAREST: u32 = 2;
const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;
const DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME: u32 = 1;
const DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO: u32 = 9;
const DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL: u32 = 11;
/// `DISPLAYCONFIG_SDR_WHITE_LEVEL::SDRWhiteLevel` is in thousandths of 80 nits.
const SDR_WHITE_LEVEL_UNIT_NITS: f32 = 80.0 / 1000.0;
/// `advancedColorEnabled`, the second bit of `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO`'s flags.
const ADVANCED_COLOR_ENABLED: u32 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Luid {
    low: u32,
    high: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathSourceInfo {
    adapter: Luid,
    id: u32,
    mode_index: u32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathTargetInfo {
    adapter: Luid,
    id: u32,
    mode_index: u32,
    output_technology: u32,
    rotation: u32,
    scaling: u32,
    refresh_numerator: u32,
    refresh_denominator: u32,
    scan_line_ordering: u32,
    available: i32,
    flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PathInfo {
    source: PathSourceInfo,
    target: PathTargetInfo,
    flags: u32,
}

/// `DISPLAYCONFIG_MODE_INFO`, read only to make room for: 64 bytes, aligned to 8.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ModeInfo([u64; 8]);

#[repr(C)]
struct Header {
    kind: u32,
    size: u32,
    adapter: Luid,
    id: u32,
}

#[repr(C)]
struct SourceName {
    header: Header,
    gdi_name: [u16; 32],
}

#[repr(C)]
struct SdrWhiteLevel {
    header: Header,
    level: u32,
}

#[repr(C)]
struct AdvancedColorInfo {
    header: Header,
    flags: u32,
    encoding: u32,
    bits_per_channel: u32,
}

#[repr(C)]
struct MonitorInfoEx {
    size: u32,
    monitor: [i32; 4],
    work: [i32; 4],
    flags: u32,
    device: [u16; 32],
}

/// `DXGI_OUTPUT_DESC1`.
#[repr(C)]
struct OutputDesc1 {
    device_name: [u16; 32],
    desktop: [i32; 4],
    attached: i32,
    rotation: u32,
    monitor: *mut c_void,
    bits_per_color: u32,
    color_space: u32,
    primaries: [f32; 8],
    min_luminance: f32,
    max_luminance: f32,
    max_full_frame_luminance: f32,
}

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const IID_IDXGI_FACTORY1: Guid = Guid(
    0x770a_ae78,
    0xf26f,
    0x4dba,
    [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
);
const IID_IDXGI_OUTPUT6: Guid = Guid(
    0x0683_46e8,
    0xaaec,
    0x4b84,
    [0xad, 0xd7, 0x13, 0x7f, 0x51, 0x3f, 0x77, 0xa1],
);
/// Each method's place in its interface's table, counted from `IUnknown`'s three.
const RELEASE: usize = 2;
const QUERY_INTERFACE: usize = 0;
/// `IDXGIFactory::EnumAdapters` and `IDXGIAdapter::EnumOutputs`, each after `IDXGIObject`'s four.
const ENUM_ADAPTERS: usize = 7;
const ENUM_OUTPUTS: usize = 7;
/// `IDXGIOutput6::GetDesc1`, after the twelve of `IDXGIOutput`, the four of `IDXGIOutput1`, and
/// one each of `IDXGIOutput2` to `IDXGIOutput5`.
const GET_DESC1: usize = 27;

#[link(name = "dxgi")]
unsafe extern "system" {
    fn CreateDXGIFactory1(iid: *const Guid, factory: *mut *mut c_void) -> i32;
}

/// The function at `index` of the COM object `this`'s table.
unsafe fn method<F: Copy>(this: *mut c_void, index: usize) -> F {
    unsafe {
        let table = *(this as *const *const usize);
        std::mem::transmute_copy(&*table.add(index))
    }
}

unsafe fn release(this: *mut c_void) {
    unsafe { method::<unsafe extern "system" fn(*mut c_void) -> u32>(this, RELEASE)(this) };
}

/// The brightest `monitor` shows, in nits, as DXGI reports it: what Windows HDR Calibration
/// set, or the display's own report.
fn peak_nits_of(monitor: *mut c_void) -> Result<f32, String> {
    type Enum = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type Query = unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
    type GetDesc1 = unsafe extern "system" fn(*mut c_void, *mut OutputDesc1) -> i32;
    unsafe {
        let mut factory = std::ptr::null_mut();
        let made = CreateDXGIFactory1(&IID_IDXGI_FACTORY1, &mut factory);
        if made < 0 {
            return Err(format!("DXGI could not be opened (error {made:#x})"));
        }
        let mut found = None;
        let mut adapter_index = 0;
        loop {
            let mut adapter = std::ptr::null_mut();
            if method::<Enum>(factory, ENUM_ADAPTERS)(factory, adapter_index, &mut adapter) < 0 {
                break;
            }
            adapter_index += 1;
            let mut output_index = 0;
            loop {
                let mut output = std::ptr::null_mut();
                if method::<Enum>(adapter, ENUM_OUTPUTS)(adapter, output_index, &mut output) < 0 {
                    break;
                }
                output_index += 1;
                let mut output6 = std::ptr::null_mut();
                if method::<Query>(output, QUERY_INTERFACE)(
                    output,
                    &IID_IDXGI_OUTPUT6,
                    &mut output6,
                ) >= 0
                {
                    let mut desc: OutputDesc1 = std::mem::zeroed();
                    if method::<GetDesc1>(output6, GET_DESC1)(output6, &mut desc) >= 0
                        && desc.monitor == monitor
                    {
                        found = Some(desc.max_luminance);
                    }
                    release(output6);
                }
                release(output);
            }
            release(adapter);
        }
        release(factory);
        match found {
            Some(nits) if nits > 0.0 => Ok(nits),
            Some(_) => Err("DXGI reports no peak brightness for the window's monitor".into()),
            None => Err("DXGI lists no output for the window's monitor".into()),
        }
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromWindow(window: *mut c_void, flags: u32) -> *mut c_void;
    fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfoEx) -> i32;
    fn GetDisplayConfigBufferSizes(flags: u32, paths: *mut u32, modes: *mut u32) -> i32;
    fn QueryDisplayConfig(
        flags: u32,
        path_count: *mut u32,
        paths: *mut PathInfo,
        mode_count: *mut u32,
        modes: *mut ModeInfo,
        topology: *mut c_void,
    ) -> i32;
    fn DisplayConfigGetDeviceInfo(header: *mut Header) -> i32;
}

/// What the display a window is on shows, as Windows has it set.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Display {
    pub hdr: bool,
    pub sdr_white_nits: f32,
    /// The brightest the display shows, when DXGI says.
    pub peak_nits: Result<f32, String>,
}

fn header<T>(kind: u32, adapter: Luid, id: u32) -> Header {
    Header {
        kind,
        size: size_of::<T>() as u32,
        adapter,
        id,
    }
}

/// The active display paths, read again while the count changes under the read.
fn active_paths() -> Result<Vec<PathInfo>, String> {
    loop {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        let sized = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if sized != 0 {
            return Err(format!(
                "the display configuration could not be sized (error {sized})"
            ));
        }
        let mut paths = vec![PathInfo::default(); path_count as usize];
        let mut modes = vec![ModeInfo::default(); mode_count as usize];
        let read = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        match read {
            0 => {
                paths.truncate(path_count as usize);
                return Ok(paths);
            }
            ERROR_INSUFFICIENT_BUFFER => continue,
            failed => {
                return Err(format!(
                    "the display configuration could not be read (error {failed})"
                ));
            }
        }
    }
}

/// The display `window` is on, by the GDI name of its monitor matched to an active path.
pub(super) fn display_of(window: *mut c_void) -> Result<Display, String> {
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let mut info = MonitorInfoEx {
        size: size_of::<MonitorInfoEx>() as u32,
        monitor: [0; 4],
        work: [0; 4],
        flags: 0,
        device: [0; 32],
    };
    if monitor.is_null() || unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return Err("the window's monitor could not be found".into());
    }
    for path in active_paths()? {
        let mut name = SourceName {
            header: header::<SourceName>(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                path.source.adapter,
                path.source.id,
            ),
            gdi_name: [0; 32],
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut name.header) } != 0
            || name.gdi_name != info.device
        {
            continue;
        }
        let (adapter, id) = (path.target.adapter, path.target.id);
        let mut white = SdrWhiteLevel {
            header: header::<SdrWhiteLevel>(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                adapter,
                id,
            ),
            level: 0,
        };
        let white_read = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) };
        if white_read != 0 || white.level == 0 {
            return Err(format!(
                "the display's SDR white level could not be read (error {white_read})"
            ));
        }
        let mut color = AdvancedColorInfo {
            header: header::<AdvancedColorInfo>(
                DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                adapter,
                id,
            ),
            flags: 0,
            encoding: 0,
            bits_per_channel: 0,
        };
        let color_read = unsafe { DisplayConfigGetDeviceInfo(&mut color.header) };
        if color_read != 0 {
            return Err(format!(
                "the display's colour settings could not be read (error {color_read})"
            ));
        }
        return Ok(Display {
            hdr: color.flags & ADVANCED_COLOR_ENABLED != 0,
            sdr_white_nits: white.level as f32 * SDR_WHITE_LEVEL_UNIT_NITS,
            peak_nits: peak_nits_of(monitor),
        });
    }
    Err("the window's monitor is on no active display".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_structures_are_the_sizes_windows_declares() {
        assert_eq!(size_of::<PathInfo>(), 72);
        assert_eq!(size_of::<ModeInfo>(), 64);
        assert_eq!(size_of::<Header>(), 20);
        assert_eq!(size_of::<SourceName>(), 84);
        assert_eq!(size_of::<SdrWhiteLevel>(), 24);
        assert_eq!(size_of::<AdvancedColorInfo>(), 32);
        assert_eq!(size_of::<MonitorInfoEx>(), 104);
        assert_eq!(size_of::<OutputDesc1>(), 152);
        assert_eq!(size_of::<Guid>(), 16);
    }
}
