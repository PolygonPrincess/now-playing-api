use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::transmute_copy;
use std::path::PathBuf;

pub(crate) const LOG_ERROR: c_int = 100;
pub(crate) const LOG_WARNING: c_int = 200;
pub(crate) const LOG_INFO: c_int = 300;
pub(crate) const LOG_DEBUG: c_int = 400;

pub(crate) type ObsBlogFn = unsafe extern "C" fn(c_int, *const c_char, ...);
type ObsModuleGetConfigPathFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
type BfreeFn = unsafe extern "C" fn(*mut c_void);

#[cfg(unix)]
pub(crate) unsafe fn resolve_raw_symbol(name: &[u8]) -> Option<*mut c_void> {
    let ptr = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        None
    } else {
        Some(ptr)
    }
}

#[cfg(windows)]
pub(crate) unsafe fn resolve_raw_symbol(name: &[u8]) -> Option<*mut c_void> {
    use windows::core::PCSTR;
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

    let sym = PCSTR::from_raw(name.as_ptr());
    for module_name in [b"obs.dll\0".as_ptr(), b"obs-frontend-api.dll\0".as_ptr()] {
        if let Ok(handle) = GetModuleHandleA(PCSTR::from_raw(module_name)) {
            if let Some(addr) = GetProcAddress(handle, sym) {
                return Some(addr as *mut c_void);
            }
        }
    }
    None
}

#[cfg(not(any(unix, windows)))]
pub(crate) unsafe fn resolve_raw_symbol(_name: &[u8]) -> Option<*mut c_void> {
    None
}

pub(crate) unsafe fn load_fn<T: Copy>(name: &[u8]) -> Option<T> {
    let raw = resolve_raw_symbol(name)?;
    Some(transmute_copy(&raw))
}

pub(crate) unsafe fn resolve_blog() -> Option<ObsBlogFn> {
    load_fn(b"blog\0")
}

/// Logs a message to OBS's native `blog()` using `"%s"` so arbitrary `%`
/// characters in metadata or error strings can never trigger format-string UB.
pub(crate) fn write_blog(blog_fn: ObsBlogFn, level: c_int, message: &str) {
    let sanitized = format!("[obs-now-playing-api] {}", message.replace('\0', ""));
    let c_msg = CString::new(sanitized).unwrap_or_else(|_| CString::new("").unwrap());
    unsafe {
        blog_fn(level, b"%s\0".as_ptr() as *const c_char, c_msg.as_ptr());
    }
}

/// Resolves an OBS-managed plugin config path via `obs_module_get_config_path`
/// (supporting Windows Portable Mode and Flatpak sandboxes), freeing the
/// returned C string with `bfree` immediately after copying.
pub(crate) fn obs_module_config_path(filename: &[u8]) -> Option<PathBuf> {
    let module = crate::obs_current_module();
    if module.is_null() {
        return None;
    }

    unsafe {
        let get_config_path: ObsModuleGetConfigPathFn =
            load_fn(b"obs_module_get_config_path\0")?;
        let bfree: BfreeFn = load_fn(b"bfree\0")?;

        let raw = get_config_path(module, filename.as_ptr() as *const c_char);
        if raw.is_null() {
            return None;
        }

        let path = c_ptr_to_path_buf(raw);
        bfree(raw as *mut c_void);

        if path.as_os_str().is_empty() {
            None
        } else {
            Some(path)
        }
    }
}

#[cfg(unix)]
unsafe fn c_ptr_to_path_buf(raw: *const c_char) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let bytes = CStr::from_ptr(raw).to_bytes();
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
unsafe fn c_ptr_to_path_buf(raw: *const c_char) -> PathBuf {
    PathBuf::from(CStr::from_ptr(raw).to_string_lossy().into_owned())
}
