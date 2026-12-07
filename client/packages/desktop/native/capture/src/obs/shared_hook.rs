//! What a game capture shares with every other program on the machine that uses OBS's hook,
//! OBS Studio among them, read as a game capture starts so the log says what the capture met.
//! OBS's `win-capture` module, as it loads, keeps one copy of the hook for all of them in
//! `%ProgramData%\obs-studio-hook\` (the newest version any of them brought; a copy of a higher
//! major version than its own is left alone and not used), and registers that copy's
//! `obs-vulkan64.json` as a Vulkan implicit layer, under HKLM from an elevated process and HKCU
//! otherwise, which every Vulkan program then loads as it starts. It speaks to a hook in a game
//! through objects named by the game's process id alone, so two programs capturing one game
//! meet in the same hook. See `client/docs/architecture/screen-sharing-and-game-capture/`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr;

const CSIDL_COMMON_APPDATA: i32 = 0x23;
const MAX_PATH: usize = 260;
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as i32 as isize;
const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
const RRF_SUBKEY_WOW6464KEY: u32 = 0x0001_0000;
const ERROR_SUCCESS: i32 = 0;
const ERROR_FILE_NOT_FOUND: i32 = 2;
const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const TH32CS_SNAPMODULE: u32 = 0x0000_0008;
const TH32CS_SNAPMODULE32: u32 = 0x0000_0010;
const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
/// `Implicit layers` as the Vulkan loader reads them, each value named by a layer's manifest.
const IMPLICIT_LAYERS: &str = r"SOFTWARE\Khronos\Vulkan\ImplicitLayers";
/// OBS Studio's own executable, as its 64-bit release names it.
const OBS_STUDIO: &str = "obs64.exe";
const HOOK_FILES: [&str; 2] = ["graphics-hook64.dll", "graphics-hook32.dll"];

/// Laid out as Windows declares it; only some of its fields are read.
#[repr(C)]
#[allow(dead_code)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    process_id: u32,
    default_heap_id: usize,
    module_id: u32,
    threads: u32,
    parent_process_id: u32,
    priority_base: i32,
    flags: u32,
    exe_file: [u16; MAX_PATH],
}

/// Laid out as Windows declares it; only some of its fields are read.
#[repr(C)]
#[allow(dead_code)]
struct ModuleEntry {
    size: u32,
    module_id: u32,
    process_id: u32,
    global_usage: u32,
    process_usage: u32,
    base_address: *mut u8,
    base_size: u32,
    module: *mut c_void,
    module_name: [u16; 256],
    exe_path: [u16; MAX_PATH],
}

/// Laid out as Windows declares it; only some of its fields are read.
#[repr(C)]
#[allow(dead_code)]
struct FixedFileInfo {
    signature: u32,
    struct_version: u32,
    file_version_ms: u32,
    file_version_ls: u32,
    product_version_ms: u32,
    product_version_ls: u32,
    flags_mask: u32,
    flags: u32,
    os: u32,
    file_type: u32,
    file_subtype: u32,
    file_date_ms: u32,
    file_date_ls: u32,
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFolderPathW(
        owner: *mut c_void,
        folder: i32,
        token: *mut c_void,
        flags: u32,
        path: *mut u16,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        sub_key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "version")]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, handle: u32, length: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(
        block: *const c_void,
        sub_block: *const u16,
        buffer: *mut *mut c_void,
        length: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> *mut c_void;
    fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
    fn Module32FirstW(snapshot: *mut c_void, entry: *mut ModuleEntry) -> i32;
    fn Module32NextW(snapshot: *mut c_void, entry: *mut ModuleEntry) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetLastError() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn from_wide(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// `%ProgramData%\obs-studio-hook`, found as OBS finds it.
fn shared_directory() -> Option<PathBuf> {
    let mut path = [0u16; MAX_PATH];
    let found = unsafe {
        SHGetFolderPathW(
            ptr::null_mut(),
            CSIDL_COMMON_APPDATA,
            ptr::null_mut(),
            0,
            path.as_mut_ptr(),
        )
    };
    (found == 0).then(|| PathBuf::from(from_wide(&path)).join("obs-studio-hook"))
}

/// A file's version as its resource gives it (`1.8.8.0`), or why it could not be read.
fn file_version(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Err("absent".into());
    }
    let path_wide = wide(&path.to_string_lossy());
    unsafe {
        let mut ignored = 0;
        let length = GetFileVersionInfoSizeW(path_wide.as_ptr(), &mut ignored);
        if length == 0 {
            return Err(format!("no version ({})", GetLastError()));
        }
        let mut block = vec![0u8; length as usize];
        if GetFileVersionInfoW(path_wide.as_ptr(), 0, length, block.as_mut_ptr().cast()) == 0 {
            return Err(format!("unreadable version ({})", GetLastError()));
        }
        let mut info: *mut c_void = ptr::null_mut();
        let mut info_length = 0;
        let root = wide(r"\");
        if VerQueryValueW(
            block.as_ptr().cast(),
            root.as_ptr(),
            &mut info,
            &mut info_length,
        ) == 0
            || info.is_null()
            || (info_length as usize) < size_of::<FixedFileInfo>()
        {
            return Err("no fixed version".into());
        }
        let info = &*info.cast::<FixedFileInfo>();
        Ok(format!(
            "{}.{}.{}.{}",
            info.file_version_ms >> 16,
            info.file_version_ms & 0xffff,
            info.file_version_ls >> 16,
            info.file_version_ls & 0xffff
        ))
    }
}

/// Where the shared layer manifest is registered: `HKLM`, `HKCU`, both, or neither, each with
/// whether the loader takes it (a value of 0) or it is turned off.
fn layer_registrations(manifest: &Path) -> String {
    let sub_key = wide(IMPLICIT_LAYERS);
    let value = wide(&manifest.to_string_lossy());
    let mut found = Vec::new();
    for (name, key) in [("HKLM", HKEY_LOCAL_MACHINE), ("HKCU", HKEY_CURRENT_USER)] {
        let mut data = 0u32;
        let mut size = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                key,
                sub_key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
                ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        match status {
            ERROR_SUCCESS if data == 0 => found.push(format!("{name} (on)")),
            ERROR_SUCCESS => found.push(format!("{name} (turned off, {data})")),
            ERROR_FILE_NOT_FOUND => {}
            error => found.push(format!("{name} (unreadable, {error})")),
        }
    }
    if found.is_empty() {
        "not registered".into()
    } else {
        format!("registered under {}", found.join(" and "))
    }
}

/// Whether a process named `OBS_STUDIO` runs, as far as the processes can be listed.
fn obs_studio_running() -> Result<bool, String> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "the processes could not be listed ({})",
                GetLastError()
            ));
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        let mut running = false;
        while more {
            if from_wide(&entry.exe_file).eq_ignore_ascii_case(OBS_STUDIO) {
                running = true;
                break;
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        Ok(running)
    }
}

/// The path of the copy of OBS's hook `process` has loaded, if any, as far as its modules can
/// be listed (a protected game's often cannot).
fn hook_in(process: u32) -> Result<Option<String>, String> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, process);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(format!(
                "its modules could not be listed ({})",
                GetLastError()
            ));
        }
        let mut entry: ModuleEntry = std::mem::zeroed();
        entry.size = size_of::<ModuleEntry>() as u32;
        let mut more = Module32FirstW(snapshot, &mut entry) != 0;
        let mut found = None;
        while more {
            let name = from_wide(&entry.module_name);
            if HOOK_FILES
                .iter()
                .any(|hook| name.eq_ignore_ascii_case(hook))
            {
                found = Some(from_wide(&entry.exe_path));
                break;
            }
            more = Module32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        Ok(found)
    }
}

/// Logs what a game capture of the window its `settings` (as JSON) name meets before it starts:
/// the shared copy of the hook against the one this helper brought, the Vulkan layer's
/// registration, whether OBS Studio runs, and whether the game has the hook loaded already (by
/// the Vulkan layer as it started, or by another program's capture).
pub(super) fn log_shared_hook(settings: Option<&str>) {
    // As OBS's module finds its own copy: from the working directory, which is libobs's
    // (`run_from_libobs_directory`).
    let ours = std::env::current_dir()
        .map(|directory| {
            directory
                .join(r"..\..\data\obs-plugins\win-capture")
                .join(HOOK_FILES[0])
        })
        .map_err(|error| error.to_string())
        .and_then(|path| file_version(&path));
    let (shared, layer) = match shared_directory() {
        Some(directory) => (
            file_version(&directory.join(HOOK_FILES[0])),
            layer_registrations(&directory.join("obs-vulkan64.json")),
        ),
        None => (
            Err("ProgramData could not be found".into()),
            "unknown".into(),
        ),
    };
    let obs_studio = match obs_studio_running() {
        Ok(true) => "OBS Studio is running".to_string(),
        Ok(false) => "OBS Studio is not running".to_string(),
        Err(reason) => format!("whether OBS Studio runs is unknown: {reason}"),
    };
    let game = match settings.map(super::process_watch::process_named) {
        None => "the capture names no window".to_string(),
        Some(Err(reason)) => format!("the game's process is unknown: {reason}"),
        Some(Ok((process, executable))) => match hook_in(process) {
            Ok(Some(path)) => format!("{executable} has OBS's hook loaded already, from {path}"),
            Ok(None) => format!("{executable} has no OBS hook loaded yet"),
            Err(reason) => {
                format!("whether {executable} has OBS's hook loaded is unknown: {reason}")
            }
        },
    };
    let version = |read: Result<String, String>| read.unwrap_or_else(|reason| reason);
    eprintln!(
        "aspen-capture: OBS's shared hook: the shared copy is {}, ours is {}; its Vulkan layer is \
         {layer}; {obs_studio}; {game}",
        version(shared),
        version(ours),
    );
}
