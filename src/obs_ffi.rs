use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::mem::transmute_copy;
use std::path::PathBuf;
use std::ptr;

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

type ObsSourceReleaseFn = unsafe extern "C" fn(*mut c_void);
type ObsDataReleaseFn = unsafe extern "C" fn(*mut c_void);

struct ObsSourceGuard {
    ptr: *mut c_void,
    release_fn: ObsSourceReleaseFn,
}

impl ObsSourceGuard {
    fn new(ptr: *mut c_void, release_fn: ObsSourceReleaseFn) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr, release_fn })
        }
    }

    fn as_ptr(&self) -> *mut c_void {
        self.ptr
    }
}

impl Drop for ObsSourceGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                (self.release_fn)(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

struct ObsDataGuard {
    ptr: *mut c_void,
    release_fn: ObsDataReleaseFn,
}

impl ObsDataGuard {
    fn new(ptr: *mut c_void, release_fn: ObsDataReleaseFn) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr, release_fn })
        }
    }

    fn as_ptr(&self) -> *mut c_void {
        self.ptr
    }
}

impl Drop for ObsDataGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                (self.release_fn)(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserSourceResult {
    Created {
        source_name: String,
        scene_name: String,
        width: i64,
        height: i64,
    },
    UpdatedExisting {
        source_name: String,
        scene_name: String,
    },
    UpdatedAndAddedToScene {
        source_name: String,
        scene_name: String,
    },
    BrowserSourceUnavailable,
    NoActiveScene,
    NameConflict {
        source_name: String,
        existing_id: String,
    },
    ObsApiUnavailable(String),
    CreateFailed(String),
}

type ObsFrontendPreviewProgramModeActiveFn = unsafe extern "C" fn() -> bool;
type ObsFrontendGetSceneFn = unsafe extern "C" fn() -> *mut c_void;
type ObsSourceGetDisplayNameFn = unsafe extern "C" fn(*const c_char) -> *const c_char;
type ObsGetSourceByNameFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type ObsSourceGetStrFn = unsafe extern "C" fn(*const c_void) -> *const c_char;
type ObsSourceCreateFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void, *mut c_void) -> *mut c_void;
type ObsSourceGetSettingsFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type ObsSourceUpdateFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type ObsSceneFromSourceFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;
type ObsSceneFindSourceFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type ObsSceneAddFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type ObsDataCreateFn = unsafe extern "C" fn() -> *mut c_void;
type ObsDataSetStringFn = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char);
type ObsDataSetIntFn = unsafe extern "C" fn(*mut c_void, *const c_char, i64);
type ObsDataSetBoolFn = unsafe extern "C" fn(*mut c_void, *const c_char, bool);

struct BrowserSourceApi {
    obs_frontend_preview_program_mode_active: Option<ObsFrontendPreviewProgramModeActiveFn>,
    obs_frontend_get_current_preview_scene: Option<ObsFrontendGetSceneFn>,
    obs_frontend_get_current_scene: ObsFrontendGetSceneFn,
    obs_source_get_display_name: ObsSourceGetDisplayNameFn,
    obs_get_source_by_name: ObsGetSourceByNameFn,
    obs_source_get_id: ObsSourceGetStrFn,
    obs_source_get_name: ObsSourceGetStrFn,
    obs_source_create: ObsSourceCreateFn,
    obs_source_get_settings: ObsSourceGetSettingsFn,
    obs_source_update: ObsSourceUpdateFn,
    obs_source_release: ObsSourceReleaseFn,
    obs_scene_from_source: ObsSceneFromSourceFn,
    obs_scene_find_source: ObsSceneFindSourceFn,
    obs_scene_add: ObsSceneAddFn,
    obs_data_create: ObsDataCreateFn,
    obs_data_release: ObsDataReleaseFn,
    obs_data_set_string: ObsDataSetStringFn,
    obs_data_set_int: ObsDataSetIntFn,
    obs_data_set_bool: ObsDataSetBoolFn,
}

impl BrowserSourceApi {
    unsafe fn load() -> Result<Self, String> {
        macro_rules! req {
            ($name:literal) => {
                load_fn($name).ok_or_else(|| {
                    let s = std::str::from_utf8($name)
                        .unwrap_or("")
                        .trim_end_matches('\0');
                    format!("Missing OBS symbol: {s}")
                })?
            };
        }

        Ok(Self {
            obs_frontend_preview_program_mode_active: load_fn(
                b"obs_frontend_preview_program_mode_active\0",
            ),
            obs_frontend_get_current_preview_scene: load_fn(
                b"obs_frontend_get_current_preview_scene\0",
            ),
            obs_frontend_get_current_scene: req!(b"obs_frontend_get_current_scene\0"),
            obs_source_get_display_name: req!(b"obs_source_get_display_name\0"),
            obs_get_source_by_name: req!(b"obs_get_source_by_name\0"),
            obs_source_get_id: req!(b"obs_source_get_id\0"),
            obs_source_get_name: req!(b"obs_source_get_name\0"),
            obs_source_create: req!(b"obs_source_create\0"),
            obs_source_get_settings: req!(b"obs_source_get_settings\0"),
            obs_source_update: req!(b"obs_source_update\0"),
            obs_source_release: req!(b"obs_source_release\0"),
            obs_scene_from_source: req!(b"obs_scene_from_source\0"),
            obs_scene_find_source: req!(b"obs_scene_find_source\0"),
            obs_scene_add: req!(b"obs_scene_add\0"),
            obs_data_create: req!(b"obs_data_create\0"),
            obs_data_release: req!(b"obs_data_release\0"),
            obs_data_set_string: req!(b"obs_data_set_string\0"),
            obs_data_set_int: req!(b"obs_data_set_int\0"),
            obs_data_set_bool: req!(b"obs_data_set_bool\0"),
        })
    }
}

fn c_str_lossy(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

unsafe fn read_c_str_or_empty(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

pub fn create_or_update_browser_source(
    source_name: &str,
    url: &str,
    width: i64,
    height: i64,
) -> BrowserSourceResult {
    let api = match unsafe { BrowserSourceApi::load() } {
        Ok(api) => api,
        Err(err) => return BrowserSourceResult::ObsApiUnavailable(err),
    };

    unsafe {
        let browser_id = b"browser_source\0".as_ptr() as *const c_char;
        if (api.obs_source_get_display_name)(browser_id).is_null() {
            return BrowserSourceResult::BrowserSourceUnavailable;
        }

        let is_studio_mode = api
            .obs_frontend_preview_program_mode_active
            .map(|f| f())
            .unwrap_or(false);

        let preview_scene = if is_studio_mode {
            api.obs_frontend_get_current_preview_scene
                .and_then(|f| ObsSourceGuard::new(f(), api.obs_source_release))
        } else {
            None
        };

        let scene_src = match preview_scene.or_else(|| {
            ObsSourceGuard::new(
                (api.obs_frontend_get_current_scene)(),
                api.obs_source_release,
            )
        }) {
            Some(guard) => guard,
            None => return BrowserSourceResult::NoActiveScene,
        };

        // Borrowed scene pointer; do not release separately.
        let scene = (api.obs_scene_from_source)(scene_src.as_ptr());
        if scene.is_null() {
            return BrowserSourceResult::NoActiveScene;
        }

        let scene_name = read_c_str_or_empty((api.obs_source_get_name)(scene_src.as_ptr()));
        let c_name = c_str_lossy(source_name);
        let c_url = c_str_lossy(url);

        if let Some(existing) = ObsSourceGuard::new(
            (api.obs_get_source_by_name)(c_name.as_ptr()),
            api.obs_source_release,
        ) {
            let existing_id = read_c_str_or_empty((api.obs_source_get_id)(existing.as_ptr()));
            if existing_id != "browser_source" {
                return BrowserSourceResult::NameConflict {
                    source_name: source_name.to_string(),
                    existing_id,
                };
            }

            let Some(settings) = ObsDataGuard::new(
                (api.obs_source_get_settings)(existing.as_ptr()),
                api.obs_data_release,
            ) else {
                return BrowserSourceResult::CreateFailed(
                    "Failed to read existing browser source settings.".to_string(),
                );
            };

            (api.obs_data_set_string)(
                settings.as_ptr(),
                b"url\0".as_ptr() as *const c_char,
                c_url.as_ptr(),
            );
            (api.obs_source_update)(existing.as_ptr(), settings.as_ptr());

            let in_scene = !(api.obs_scene_find_source)(scene, c_name.as_ptr()).is_null();
            if !in_scene {
                (api.obs_scene_add)(scene, existing.as_ptr());
                return BrowserSourceResult::UpdatedAndAddedToScene {
                    source_name: source_name.to_string(),
                    scene_name,
                };
            }

            return BrowserSourceResult::UpdatedExisting {
                source_name: source_name.to_string(),
                scene_name,
            };
        }

        let Some(settings) = ObsDataGuard::new((api.obs_data_create)(), api.obs_data_release)
        else {
            return BrowserSourceResult::CreateFailed(
                "Failed to allocate obs_data_t for browser source.".to_string(),
            );
        };

        (api.obs_data_set_string)(
            settings.as_ptr(),
            b"url\0".as_ptr() as *const c_char,
            c_url.as_ptr(),
        );
        (api.obs_data_set_int)(
            settings.as_ptr(),
            b"width\0".as_ptr() as *const c_char,
            width,
        );
        (api.obs_data_set_int)(
            settings.as_ptr(),
            b"height\0".as_ptr() as *const c_char,
            height,
        );
        (api.obs_data_set_bool)(
            settings.as_ptr(),
            b"reroute_audio\0".as_ptr() as *const c_char,
            false,
        );

        let Some(created) = ObsSourceGuard::new(
            (api.obs_source_create)(
                browser_id,
                c_name.as_ptr(),
                settings.as_ptr(),
                ptr::null_mut(),
            ),
            api.obs_source_release,
        ) else {
            return BrowserSourceResult::CreateFailed(
                "obs_source_create returned null for browser_source.".to_string(),
            );
        };

        (api.obs_scene_add)(scene, created.as_ptr());

        BrowserSourceResult::Created {
            source_name: source_name.to_string(),
            scene_name,
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_or_update_browser_source_returns_unavailable_outside_obs() {
        let result = create_or_update_browser_source(
            "Now Playing Overlay",
            "http://127.0.0.1:8080/overlay",
            420,
            136,
        );
        assert!(
            matches!(result, BrowserSourceResult::ObsApiUnavailable(_)),
            "expected ObsApiUnavailable outside OBS, got {result:?}"
        );
    }
}
