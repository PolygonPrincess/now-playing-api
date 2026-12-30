use crate::clipboard;
use crate::config::{format_bind_address, Config, MAX_INTERVAL_SECS, MIN_INTERVAL_SECS};
use crate::media::{format_detected_players, DetectedPlayer};
use crate::obs_ffi::{create_or_update_browser_source, load_fn, BrowserSourceResult};
use crate::ServerStatus;
use std::ffi::{c_char, c_void, CStr, CString};
use std::mem::size_of;
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::sync::{Arc, OnceLock, RwLock};

const OBS_SOURCE_TYPE_INPUT: u32 = 0;
const OBS_SOURCE_CAP_DISABLED: u32 = 1 << 10;
const OBS_PROPERTIES_DEFER_UPDATE: u32 = 1 << 0;
const OBS_TEXT_DEFAULT: u32 = 0;
const OBS_TEXT_INFO: u32 = 3;
const OBS_TEXT_INFO_NORMAL: u32 = 0;
const OBS_TEXT_INFO_WARNING: u32 = 1;
const OBS_TEXT_INFO_ERROR: u32 = 2;
const OBS_EDITABLE_LIST_TYPE_STRINGS: u32 = 0;

const SOURCE_ID: &[u8] = b"obs_now_playing_api_settings\0";
const SOURCE_NAME: &[u8] = b"Now Playing API Settings\0";
const MENU_ITEM_NAME: &[u8] = b"Now Playing API Settings\0";

const DEFAULT_BROWSER_SOURCE_NAME: &str = "Now Playing Overlay";
const DEFAULT_OVERLAY_WIDTH: i64 = 420;
const DEFAULT_OVERLAY_HEIGHT: i64 = 136;

const PROP_OVERLAY_URL: &[u8] = b"overlay_url\0";
const PROP_OVERLAY_URL_COPY: &[u8] = b"overlay_url_copy\0";
const PROP_COPY_URL_BTN: &[u8] = b"copy_overlay_url\0";
const PROP_ADD_BROWSER_SOURCE_BTN: &[u8] = b"add_browser_source\0";
const PROP_QUICK_SETUP_STATUS: &[u8] = b"quick_setup_status\0";
const PROP_DETECTED_PLAYERS: &[u8] = b"detected_players\0";
const PROP_REFRESH_PLAYERS: &[u8] = b"refresh_players\0";
const PROP_IGNORE_BROWSERS: &[u8] = b"ignore_browsers\0";
const PROP_PREFER_DEDICATED: &[u8] = b"prefer_dedicated_players\0";
const PROP_ALLOWED_PLAYERS: &[u8] = b"allowed_players\0";
const PROP_IGNORED_PLAYERS: &[u8] = b"ignored_players\0";
const PROP_INTERVAL: &[u8] = b"interval\0";
const PROP_HOST: &[u8] = b"host\0";
const PROP_PORT: &[u8] = b"port\0";
const PROP_LIVE_REBIND_NOTE: &[u8] = b"live_rebind_note\0";
const KEY_VALUE: &[u8] = b"value\0";

#[repr(C)]
struct ObsSourceInfo {
    id: *const c_char,
    type_: u32,
    output_flags: u32,
    get_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    create: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void>,
    destroy: Option<unsafe extern "C" fn(*mut c_void)>,
    get_width: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    get_height: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
    get_defaults: Option<unsafe extern "C" fn(*mut c_void)>,
    get_properties: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    update: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
}

type ObsRegisterSourceSFn = unsafe extern "C" fn(*const ObsSourceInfo, usize);
type ObsSourceCreatePrivateFn =
    unsafe extern "C" fn(*const c_char, *const c_char, *mut c_void) -> *mut c_void;
type ObsSourceReleaseFn = unsafe extern "C" fn(*mut c_void);
type ObsSourceUpdatePropertiesFn = unsafe extern "C" fn(*mut c_void);
type ObsSourceGetSettingsFn = unsafe extern "C" fn(*const c_void) -> *mut c_void;

type ObsFrontendCb = unsafe extern "C" fn(*mut c_void);
type ObsFrontendAddToolsMenuItemFn =
    unsafe extern "C" fn(*const c_char, ObsFrontendCb, *mut c_void);
type ObsFrontendOpenSourcePropertiesFn = unsafe extern "C" fn(*mut c_void);

type ObsPropertiesCreateFn = unsafe extern "C" fn() -> *mut c_void;
type ObsPropertiesSetFlagsFn = unsafe extern "C" fn(*mut c_void, u32);
type ObsPropertiesGetFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type ObsPropertiesAddBoolFn =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> *mut c_void;
type ObsPropertiesAddIntFn =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, i32, i32, i32) -> *mut c_void;
type ObsPropertiesAddFloatFn =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, f64, f64, f64) -> *mut c_void;
type ObsPropertiesAddTextFn =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, u32) -> *mut c_void;
type ObsPropertyClickedFn =
    unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;
type ObsPropertiesAddButton2Fn = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_char,
    ObsPropertyClickedFn,
    *mut c_void,
) -> *mut c_void;
type ObsPropertiesAddEditableListFn = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    *const c_char,
    u32,
    *const c_char,
    *const c_char,
) -> *mut c_void;

type ObsPropertySetDescriptionFn = unsafe extern "C" fn(*mut c_void, *const c_char);
type ObsPropertyTextSetInfoTypeFn = unsafe extern "C" fn(*mut c_void, u32);
type ObsPropertyTextSetInfoWordWrapFn = unsafe extern "C" fn(*mut c_void, bool);

type ObsDataCreateFn = unsafe extern "C" fn() -> *mut c_void;
type ObsDataReleaseFn = unsafe extern "C" fn(*mut c_void);
type ObsDataSetStringFn = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char);
type ObsDataSetIntFn = unsafe extern "C" fn(*mut c_void, *const c_char, i64);
type ObsDataSetDoubleFn = unsafe extern "C" fn(*mut c_void, *const c_char, f64);
type ObsDataSetBoolFn = unsafe extern "C" fn(*mut c_void, *const c_char, bool);
type ObsDataSetArrayFn = unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void);
type ObsDataGetStringFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *const c_char;
type ObsDataGetIntFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> i64;
type ObsDataGetDoubleFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> f64;
type ObsDataGetBoolFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> bool;
type ObsDataGetArrayFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type ObsDataArrayCreateFn = unsafe extern "C" fn() -> *mut c_void;
type ObsDataArrayReleaseFn = unsafe extern "C" fn(*mut c_void);
type ObsDataArrayCountFn = unsafe extern "C" fn(*mut c_void) -> usize;
type ObsDataArrayItemFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
type ObsDataArrayPushBackFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize;

struct ObsApi {
    obs_register_source_s: ObsRegisterSourceSFn,
    obs_source_create_private: ObsSourceCreatePrivateFn,
    obs_source_release: ObsSourceReleaseFn,
    obs_source_update_properties: Option<ObsSourceUpdatePropertiesFn>,
    obs_source_get_settings: Option<ObsSourceGetSettingsFn>,
    obs_frontend_add_tools_menu_item: ObsFrontendAddToolsMenuItemFn,
    obs_frontend_open_source_properties: ObsFrontendOpenSourcePropertiesFn,
    obs_properties_create: ObsPropertiesCreateFn,
    obs_properties_set_flags: ObsPropertiesSetFlagsFn,
    obs_properties_get: ObsPropertiesGetFn,
    obs_properties_add_bool: ObsPropertiesAddBoolFn,
    obs_properties_add_int: ObsPropertiesAddIntFn,
    obs_properties_add_float: ObsPropertiesAddFloatFn,
    obs_properties_add_text: ObsPropertiesAddTextFn,
    obs_properties_add_button2: ObsPropertiesAddButton2Fn,
    obs_properties_add_editable_list: ObsPropertiesAddEditableListFn,
    obs_property_set_description: ObsPropertySetDescriptionFn,
    obs_property_set_long_description: Option<ObsPropertySetDescriptionFn>,
    obs_property_text_set_info_type: Option<ObsPropertyTextSetInfoTypeFn>,
    obs_property_text_set_info_word_wrap: Option<ObsPropertyTextSetInfoWordWrapFn>,
    obs_data_create: ObsDataCreateFn,
    obs_data_release: ObsDataReleaseFn,
    obs_data_set_string: ObsDataSetStringFn,
    obs_data_set_int: ObsDataSetIntFn,
    obs_data_set_double: ObsDataSetDoubleFn,
    obs_data_set_bool: ObsDataSetBoolFn,
    obs_data_set_array: ObsDataSetArrayFn,
    obs_data_set_default_string: ObsDataSetStringFn,
    obs_data_set_default_int: ObsDataSetIntFn,
    obs_data_set_default_double: ObsDataSetDoubleFn,
    obs_data_set_default_bool: ObsDataSetBoolFn,
    obs_data_set_default_array: ObsDataSetArrayFn,
    obs_data_get_string: ObsDataGetStringFn,
    obs_data_get_int: ObsDataGetIntFn,
    obs_data_get_double: ObsDataGetDoubleFn,
    obs_data_get_bool: ObsDataGetBoolFn,
    obs_data_get_array: ObsDataGetArrayFn,
    obs_data_array_create: ObsDataArrayCreateFn,
    obs_data_array_release: ObsDataArrayReleaseFn,
    obs_data_array_count: ObsDataArrayCountFn,
    obs_data_array_item: ObsDataArrayItemFn,
    obs_data_array_push_back: ObsDataArrayPushBackFn,
}

impl ObsApi {
    unsafe fn load() -> Option<Self> {
        Some(Self {
            obs_register_source_s: load_fn(b"obs_register_source_s\0")?,
            obs_source_create_private: load_fn(b"obs_source_create_private\0")?,
            obs_source_release: load_fn(b"obs_source_release\0")?,
            obs_source_update_properties: load_fn(b"obs_source_update_properties\0"),
            obs_source_get_settings: load_fn(b"obs_source_get_settings\0"),
            obs_frontend_add_tools_menu_item: load_fn(b"obs_frontend_add_tools_menu_item\0")?,
            obs_frontend_open_source_properties: load_fn(
                b"obs_frontend_open_source_properties\0",
            )?,
            obs_properties_create: load_fn(b"obs_properties_create\0")?,
            obs_properties_set_flags: load_fn(b"obs_properties_set_flags\0")?,
            obs_properties_get: load_fn(b"obs_properties_get\0")?,
            obs_properties_add_bool: load_fn(b"obs_properties_add_bool\0")?,
            obs_properties_add_int: load_fn(b"obs_properties_add_int\0")?,
            obs_properties_add_float: load_fn(b"obs_properties_add_float\0")?,
            obs_properties_add_text: load_fn(b"obs_properties_add_text\0")?,
            obs_properties_add_button2: load_fn(b"obs_properties_add_button2\0")?,
            obs_properties_add_editable_list: load_fn(b"obs_properties_add_editable_list\0")?,
            obs_property_set_description: load_fn(b"obs_property_set_description\0")?,
            obs_property_set_long_description: load_fn(b"obs_property_set_long_description\0"),
            obs_property_text_set_info_type: load_fn(b"obs_property_text_set_info_type\0"),
            obs_property_text_set_info_word_wrap: load_fn(
                b"obs_property_text_set_info_word_wrap\0",
            ),
            obs_data_create: load_fn(b"obs_data_create\0")?,
            obs_data_release: load_fn(b"obs_data_release\0")?,
            obs_data_set_string: load_fn(b"obs_data_set_string\0")?,
            obs_data_set_int: load_fn(b"obs_data_set_int\0")?,
            obs_data_set_double: load_fn(b"obs_data_set_double\0")?,
            obs_data_set_bool: load_fn(b"obs_data_set_bool\0")?,
            obs_data_set_array: load_fn(b"obs_data_set_array\0")?,
            obs_data_set_default_string: load_fn(b"obs_data_set_default_string\0")?,
            obs_data_set_default_int: load_fn(b"obs_data_set_default_int\0")?,
            obs_data_set_default_double: load_fn(b"obs_data_set_default_double\0")?,
            obs_data_set_default_bool: load_fn(b"obs_data_set_default_bool\0")?,
            obs_data_set_default_array: load_fn(b"obs_data_set_default_array\0")?,
            obs_data_get_string: load_fn(b"obs_data_get_string\0")?,
            obs_data_get_int: load_fn(b"obs_data_get_int\0")?,
            obs_data_get_double: load_fn(b"obs_data_get_double\0")?,
            obs_data_get_bool: load_fn(b"obs_data_get_bool\0")?,
            obs_data_get_array: load_fn(b"obs_data_get_array\0")?,
            obs_data_array_create: load_fn(b"obs_data_array_create\0")?,
            obs_data_array_release: load_fn(b"obs_data_array_release\0")?,
            obs_data_array_count: load_fn(b"obs_data_array_count\0")?,
            obs_data_array_item: load_fn(b"obs_data_array_item\0")?,
            obs_data_array_push_back: load_fn(b"obs_data_array_push_back\0")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionStatus {
    pub message: String,
    pub info_type: u32,
}

impl Default for ActionStatus {
    fn default() -> Self {
        Self {
            message: format!(
                "Click \"Add / Update Browser Source\" to create \"{DEFAULT_BROWSER_SOURCE_NAME}\" ({DEFAULT_OVERLAY_WIDTH}x{DEFAULT_OVERLAY_HEIGHT}) in your active scene, or copy the URL above."
            ),
            info_type: OBS_TEXT_INFO_NORMAL,
        }
    }
}

pub struct UiSharedContext {
    pub config: Arc<RwLock<Config>>,
    pub detected_players: Arc<RwLock<Vec<DetectedPlayer>>>,
    pub active_bind: Arc<RwLock<(String, u16)>>,
    pub server_status: Arc<RwLock<ServerStatus>>,
    pub action_status: Arc<RwLock<ActionStatus>>,
    pub refresh_fn: Arc<dyn Fn() + Send + Sync>,
    pub config_changed_fn: Arc<dyn Fn() + Send + Sync>,
    pub rebind_fn: Arc<dyn Fn(String, u16) + Send + Sync>,
}

struct SourceInstance {
    source: *mut c_void,
}

static OBS_API: OnceLock<ObsApi> = OnceLock::new();
static SHARED_CTX: OnceLock<RwLock<Option<Arc<UiSharedContext>>>> = OnceLock::new();

pub struct ObsUiHandle {
    source: *mut c_void,
}

unsafe impl Send for ObsUiHandle {}

impl ObsUiHandle {
    pub fn release(mut self) {
        if !self.source.is_null() {
            if let Some(api) = OBS_API.get() {
                unsafe {
                    (api.obs_source_release)(self.source);
                }
            }
            self.source = ptr::null_mut();
        }
        if let Some(lock) = SHARED_CTX.get() {
            if let Ok(mut guard) = lock.write() {
                *guard = None;
            }
        }
    }
}

fn shared_ctx() -> Option<Arc<UiSharedContext>> {
    SHARED_CTX
        .get()
        .and_then(|lock| lock.read().ok())
        .and_then(|guard| guard.clone())
}

fn to_c_string_lossy(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_else(|_| CString::new("").unwrap())
}

fn formatted_players_text(ctx: &UiSharedContext) -> String {
    let list = ctx
        .detected_players
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    format!("Detected Players:\n{}", format_detected_players(&list))
}

pub(crate) fn build_display_overlay_url(host: &str, port: u16) -> String {
    let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    if unbracketed == "0.0.0.0" || unbracketed == "::" {
        format!("http://127.0.0.1:{port}/overlay")
    } else {
        format!("http://{}/overlay", format_bind_address(host, port))
    }
}

pub(crate) fn format_server_status_ui(
    active_bind: &(String, u16),
    status: &ServerStatus,
) -> (String, u32) {
    let (host, port) = active_bind;
    let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    let is_wildcard = unbracketed == "0.0.0.0" || unbracketed == "::";
    let display_url = build_display_overlay_url(host, *port);

    match status {
        ServerStatus::Listening(bound_addr) => {
            if is_wildcard {
                (
                    format!("Overlay URL: {display_url} (listening on {bound_addr})"),
                    OBS_TEXT_INFO_NORMAL,
                )
            } else {
                (format!("Overlay URL: {display_url}"), OBS_TEXT_INFO_NORMAL)
            }
        }
        ServerStatus::Starting => (
            format!("Overlay URL: {display_url} (starting HTTP server...)"),
            OBS_TEXT_INFO_NORMAL,
        ),
        ServerStatus::BindFailed { address, error } => (
            format!("HTTP server failed to bind to {address}: {error}"),
            OBS_TEXT_INFO_ERROR,
        ),
    }
}

pub(crate) fn format_browser_source_result(result: &BrowserSourceResult) -> ActionStatus {
    match result {
        BrowserSourceResult::Created {
            source_name,
            scene_name,
            width,
            height,
        } => ActionStatus {
            message: format!(
                "Created Browser Source \"{source_name}\" ({width}x{height}) in scene \"{scene_name}\"."
            ),
            info_type: OBS_TEXT_INFO_NORMAL,
        },
        BrowserSourceResult::UpdatedExisting {
            source_name,
            scene_name,
        } => ActionStatus {
            message: format!(
                "Updated \"{source_name}\" URL in scene \"{scene_name}\"."
            ),
            info_type: OBS_TEXT_INFO_NORMAL,
        },
        BrowserSourceResult::UpdatedAndAddedToScene {
            source_name,
            scene_name,
        } => ActionStatus {
            message: format!(
                "Updated \"{source_name}\" URL and added it to scene \"{scene_name}\"."
            ),
            info_type: OBS_TEXT_INFO_NORMAL,
        },
        BrowserSourceResult::BrowserSourceUnavailable => ActionStatus {
            message: "OBS Browser Source plugin (obs-browser) is not installed in this OBS build. Copy the URL above manually.".to_string(),
            info_type: OBS_TEXT_INFO_WARNING,
        },
        BrowserSourceResult::NoActiveScene => ActionStatus {
            message: "No active OBS scene was found. Select a scene first, or copy the URL above manually.".to_string(),
            info_type: OBS_TEXT_INFO_WARNING,
        },
        BrowserSourceResult::NameConflict {
            source_name,
            existing_id,
        } => ActionStatus {
            message: format!(
                "A non-browser source named \"{source_name}\" (type: {existing_id}) already exists and was left untouched."
            ),
            info_type: OBS_TEXT_INFO_WARNING,
        },
        BrowserSourceResult::ObsApiUnavailable(reason)
        | BrowserSourceResult::CreateFailed(reason) => ActionStatus {
            message: format!("Could not configure Browser Source: {reason}"),
            info_type: OBS_TEXT_INFO_ERROR,
        },
    }
}

fn current_overlay_url(ctx: &UiSharedContext) -> String {
    let active_bind = ctx
        .active_bind
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| {
            ctx.config
                .read()
                .map(|c| (c.host.clone(), c.port))
                .unwrap_or_else(|_| ("127.0.0.1".to_string(), 8080))
        });
    build_display_overlay_url(&active_bind.0, active_bind.1)
}

fn set_action_status(ctx: &UiSharedContext, next: ActionStatus) {
    if let Ok(mut guard) = ctx.action_status.write() {
        *guard = next;
    }
}

fn current_action_status(ctx: &UiSharedContext) -> ActionStatus {
    ctx.action_status
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

unsafe fn sync_overlay_url_copy_in_source(
    api: &ObsApi,
    source_ptr: *mut c_void,
    url: &str,
) {
    if source_ptr.is_null() {
        return;
    }
    let Some(get_settings) = api.obs_source_get_settings else {
        return;
    };
    let settings = get_settings(source_ptr);
    if settings.is_null() {
        return;
    }
    let url_c = to_c_string_lossy(url);
    (api.obs_data_set_string)(
        settings,
        PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
        url_c.as_ptr(),
    );
    (api.obs_data_release)(settings);
}

unsafe fn update_quick_setup_status_prop(
    api: &ObsApi,
    props: *mut c_void,
    status: &ActionStatus,
) {
    if props.is_null() {
        return;
    }
    let prop_status = (api.obs_properties_get)(
        props,
        PROP_QUICK_SETUP_STATUS.as_ptr() as *const c_char,
    );
    if !prop_status.is_null() {
        let msg_c = to_c_string_lossy(&status.message);
        (api.obs_property_set_description)(prop_status, msg_c.as_ptr());
        if let Some(set_info_type) = api.obs_property_text_set_info_type {
            set_info_type(prop_status, status.info_type);
        }
    }
}

fn current_server_status_ui(ctx: &UiSharedContext) -> (String, u32) {
    let active_bind = ctx
        .active_bind
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ("127.0.0.1".to_string(), 8080));
    let status = ctx
        .server_status
        .read()
        .map(|g| g.clone())
        .unwrap_or(ServerStatus::Starting);
    format_server_status_ui(&active_bind, &status)
}

unsafe fn read_string_array(api: &ObsApi, settings: *mut c_void, prop: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let arr = (api.obs_data_get_array)(settings, prop.as_ptr() as *const c_char);
    if arr.is_null() {
        return out;
    }
    let count = (api.obs_data_array_count)(arr);
    for i in 0..count {
        let item = (api.obs_data_array_item)(arr, i);
        if !item.is_null() {
            let val_ptr = (api.obs_data_get_string)(item, KEY_VALUE.as_ptr() as *const c_char);
            if !val_ptr.is_null() {
                let s = CStr::from_ptr(val_ptr).to_string_lossy().trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
            }
            (api.obs_data_release)(item);
        }
    }
    (api.obs_data_array_release)(arr);
    out
}

unsafe fn write_string_array(
    api: &ObsApi,
    data: *mut c_void,
    prop: &[u8],
    entries: &[String],
) {
    let arr = (api.obs_data_array_create)();
    if arr.is_null() {
        return;
    }
    for entry in entries {
        let item = (api.obs_data_create)();
        if !item.is_null() {
            let entry_c = to_c_string_lossy(entry);
            (api.obs_data_set_string)(
                item,
                KEY_VALUE.as_ptr() as *const c_char,
                entry_c.as_ptr(),
            );
            (api.obs_data_array_push_back)(arr, item);
            (api.obs_data_release)(item);
        }
    }
    (api.obs_data_set_array)(data, prop.as_ptr() as *const c_char, arr);
    (api.obs_data_array_release)(arr);
}

unsafe extern "C" fn source_get_name(_type_data: *mut c_void) -> *const c_char {
    panic::catch_unwind(AssertUnwindSafe(|| SOURCE_NAME.as_ptr() as *const c_char))
        .unwrap_or(ptr::null())
}

unsafe extern "C" fn source_create(_settings: *mut c_void, source: *mut c_void) -> *mut c_void {
    panic::catch_unwind(AssertUnwindSafe(|| {
        Box::into_raw(Box::new(SourceInstance { source })) as *mut c_void
    }))
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn source_destroy(data: *mut c_void) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        if !data.is_null() {
            drop(Box::from_raw(data as *mut SourceInstance));
        }
    }));
}

unsafe extern "C" fn source_get_width(_data: *mut c_void) -> u32 {
    panic::catch_unwind(AssertUnwindSafe(|| 0)).unwrap_or(0)
}

unsafe extern "C" fn source_get_height(_data: *mut c_void) -> u32 {
    panic::catch_unwind(AssertUnwindSafe(|| 0)).unwrap_or(0)
}

unsafe extern "C" fn source_get_defaults(settings: *mut c_void) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        if settings.is_null() {
            return;
        }
        let Some(api) = OBS_API.get() else {
            return;
        };

        let defaults = Config::default();
        let host_c = to_c_string_lossy(&defaults.host);
        let default_url_c =
            to_c_string_lossy(&build_display_overlay_url(&defaults.host, defaults.port));

        (api.obs_data_set_default_string)(
            settings,
            PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
            default_url_c.as_ptr(),
        );

        (api.obs_data_set_default_bool)(
            settings,
            PROP_IGNORE_BROWSERS.as_ptr() as *const c_char,
            defaults.ignore_browsers,
        );
        (api.obs_data_set_default_bool)(
            settings,
            PROP_PREFER_DEDICATED.as_ptr() as *const c_char,
            defaults.prefer_dedicated_players,
        );
        (api.obs_data_set_default_double)(
            settings,
            PROP_INTERVAL.as_ptr() as *const c_char,
            defaults.interval,
        );
        (api.obs_data_set_default_string)(
            settings,
            PROP_HOST.as_ptr() as *const c_char,
            host_c.as_ptr(),
        );
        (api.obs_data_set_default_int)(
            settings,
            PROP_PORT.as_ptr() as *const c_char,
            defaults.port as i64,
        );

        let arr = (api.obs_data_array_create)();
        if !arr.is_null() {
            (api.obs_data_set_default_array)(
                settings,
                PROP_ALLOWED_PLAYERS.as_ptr() as *const c_char,
                arr,
            );
            (api.obs_data_set_default_array)(
                settings,
                PROP_IGNORED_PLAYERS.as_ptr() as *const c_char,
                arr,
            );
            (api.obs_data_array_release)(arr);
        }
    }));
}

unsafe extern "C" fn on_copy_url_clicked(
    props: *mut c_void,
    _property: *mut c_void,
    cb_data: *mut c_void,
) -> bool {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let Some(api) = OBS_API.get() else {
            return false;
        };
        let Some(ctx) = shared_ctx() else {
            return false;
        };

        let url = current_overlay_url(&ctx);
        sync_overlay_url_copy_in_source(api, cb_data, &url);

        let status = match clipboard::copy_text(&url) {
            Ok(()) => ActionStatus {
                message: format!(
                    "Copied {url} to clipboard (recommended Browser Source size: {DEFAULT_OVERLAY_WIDTH}x{DEFAULT_OVERLAY_HEIGHT})."
                ),
                info_type: OBS_TEXT_INFO_NORMAL,
            },
            Err(err) => ActionStatus {
                message: err,
                info_type: OBS_TEXT_INFO_WARNING,
            },
        };

        set_action_status(&ctx, status.clone());
        update_quick_setup_status_prop(api, props, &status);
        true
    }))
    .unwrap_or(false)
}

unsafe extern "C" fn on_add_browser_source_clicked(
    props: *mut c_void,
    _property: *mut c_void,
    cb_data: *mut c_void,
) -> bool {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let Some(api) = OBS_API.get() else {
            return false;
        };
        let Some(ctx) = shared_ctx() else {
            return false;
        };

        let url = current_overlay_url(&ctx);
        sync_overlay_url_copy_in_source(api, cb_data, &url);

        let result = create_or_update_browser_source(
            DEFAULT_BROWSER_SOURCE_NAME,
            &url,
            DEFAULT_OVERLAY_WIDTH,
            DEFAULT_OVERLAY_HEIGHT,
        );
        let status = format_browser_source_result(&result);

        set_action_status(&ctx, status.clone());
        update_quick_setup_status_prop(api, props, &status);
        true
    }))
    .unwrap_or(false)
}

unsafe extern "C" fn on_refresh_players_clicked(
    props: *mut c_void,
    _property: *mut c_void,
    _data: *mut c_void,
) -> bool {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let Some(api) = OBS_API.get() else {
            return false;
        };
        let Some(ctx) = shared_ctx() else {
            return false;
        };

        (ctx.refresh_fn)();

        if !props.is_null() {
            let prop_players = (api.obs_properties_get)(
                props,
                PROP_DETECTED_PLAYERS.as_ptr() as *const c_char,
            );
            if !prop_players.is_null() {
                let desc = to_c_string_lossy(&formatted_players_text(&ctx));
                (api.obs_property_set_description)(prop_players, desc.as_ptr());
            }

            let prop_overlay =
                (api.obs_properties_get)(props, PROP_OVERLAY_URL.as_ptr() as *const c_char);
            if !prop_overlay.is_null() {
                let (status_text, info_type) = current_server_status_ui(&ctx);
                let status_c = to_c_string_lossy(&status_text);
                (api.obs_property_set_description)(prop_overlay, status_c.as_ptr());
                if let Some(set_info_type) = api.obs_property_text_set_info_type {
                    set_info_type(prop_overlay, info_type);
                }
            }
        }

        true
    }))
    .unwrap_or(false)
}

unsafe extern "C" fn source_get_properties(data: *mut c_void) -> *mut c_void {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let Some(api) = OBS_API.get() else {
            return ptr::null_mut();
        };

        let props = (api.obs_properties_create)();
        if props.is_null() {
            return ptr::null_mut();
        }
        (api.obs_properties_set_flags)(props, OBS_PROPERTIES_DEFER_UPDATE);

        let source_ptr = if data.is_null() {
            ptr::null_mut()
        } else {
            (*(data as *const SourceInstance)).source
        };

        let ((overlay_text, overlay_info_type), players_text, quick_status) = if data.is_null() {
            (
                (
                    "Overlay URL: http://127.0.0.1:8080/overlay".to_string(),
                    OBS_TEXT_INFO_NORMAL,
                ),
                "Detected Players:\nNo media players currently detected.".to_string(),
                ActionStatus::default(),
            )
        } else if let Some(ctx) = shared_ctx() {
            (
                current_server_status_ui(&ctx),
                formatted_players_text(&ctx),
                current_action_status(&ctx),
            )
        } else {
            (
                (
                    "Overlay URL: http://127.0.0.1:8080/overlay".to_string(),
                    OBS_TEXT_INFO_NORMAL,
                ),
                "Detected Players:\nNo media players currently detected.".to_string(),
                ActionStatus::default(),
            )
        };

        let overlay_c = to_c_string_lossy(&overlay_text);
        let p_overlay = (api.obs_properties_add_text)(
            props,
            PROP_OVERLAY_URL.as_ptr() as *const c_char,
            overlay_c.as_ptr(),
            OBS_TEXT_INFO,
        );
        if !p_overlay.is_null() {
            if let Some(set_info_type) = api.obs_property_text_set_info_type {
                set_info_type(p_overlay, overlay_info_type);
            }
            if let Some(set_wrap) = api.obs_property_text_set_info_word_wrap {
                set_wrap(p_overlay, true);
            }
        }

        let p_url_copy = (api.obs_properties_add_text)(
            props,
            PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
            b"Overlay URL (420x136)\0".as_ptr() as *const c_char,
            OBS_TEXT_DEFAULT,
        );
        if !p_url_copy.is_null() {
            if let Some(set_long_desc) = api.obs_property_set_long_description {
                set_long_desc(
                    p_url_copy,
                    b"Select and copy this URL for manual Browser Source setup (recommended size: 420x136).\0"
                        .as_ptr() as *const c_char,
                );
            }
        }

        (api.obs_properties_add_button2)(
            props,
            PROP_COPY_URL_BTN.as_ptr() as *const c_char,
            b"Copy Overlay URL\0".as_ptr() as *const c_char,
            on_copy_url_clicked,
            source_ptr,
        );

        (api.obs_properties_add_button2)(
            props,
            PROP_ADD_BROWSER_SOURCE_BTN.as_ptr() as *const c_char,
            b"Add / Update Browser Source in Current Scene\0".as_ptr() as *const c_char,
            on_add_browser_source_clicked,
            source_ptr,
        );

        let quick_status_c = to_c_string_lossy(&quick_status.message);
        let p_quick_status = (api.obs_properties_add_text)(
            props,
            PROP_QUICK_SETUP_STATUS.as_ptr() as *const c_char,
            quick_status_c.as_ptr(),
            OBS_TEXT_INFO,
        );
        if !p_quick_status.is_null() {
            if let Some(set_info_type) = api.obs_property_text_set_info_type {
                set_info_type(p_quick_status, quick_status.info_type);
            }
            if let Some(set_wrap) = api.obs_property_text_set_info_word_wrap {
                set_wrap(p_quick_status, true);
            }
        }

        let players_c = to_c_string_lossy(&players_text);
        let p_players = (api.obs_properties_add_text)(
            props,
            PROP_DETECTED_PLAYERS.as_ptr() as *const c_char,
            players_c.as_ptr(),
            OBS_TEXT_INFO,
        );
        if !p_players.is_null() {
            if let Some(set_info_type) = api.obs_property_text_set_info_type {
                set_info_type(p_players, OBS_TEXT_INFO_NORMAL);
            }
            if let Some(set_wrap) = api.obs_property_text_set_info_word_wrap {
                set_wrap(p_players, true);
            }
        }

        (api.obs_properties_add_button2)(
            props,
            PROP_REFRESH_PLAYERS.as_ptr() as *const c_char,
            b"Refresh players\0".as_ptr() as *const c_char,
            on_refresh_players_clicked,
            ptr::null_mut(),
        );

        (api.obs_properties_add_bool)(
            props,
            PROP_IGNORE_BROWSERS.as_ptr() as *const c_char,
            b"Ignore web browsers\0".as_ptr() as *const c_char,
        );

        (api.obs_properties_add_bool)(
            props,
            PROP_PREFER_DEDICATED.as_ptr() as *const c_char,
            b"Prefer dedicated music players over browsers\0".as_ptr() as *const c_char,
        );

        (api.obs_properties_add_editable_list)(
            props,
            PROP_ALLOWED_PLAYERS.as_ptr() as *const c_char,
            b"Allowed players / pin players (empty = allow all)\0".as_ptr() as *const c_char,
            OBS_EDITABLE_LIST_TYPE_STRINGS,
            ptr::null(),
            ptr::null(),
        );

        (api.obs_properties_add_editable_list)(
            props,
            PROP_IGNORED_PLAYERS.as_ptr() as *const c_char,
            b"Ignored players (substrings)\0".as_ptr() as *const c_char,
            OBS_EDITABLE_LIST_TYPE_STRINGS,
            ptr::null(),
            ptr::null(),
        );

        (api.obs_properties_add_float)(
            props,
            PROP_INTERVAL.as_ptr() as *const c_char,
            b"Poll interval (seconds)\0".as_ptr() as *const c_char,
            MIN_INTERVAL_SECS,
            MAX_INTERVAL_SECS,
            0.1,
        );

        (api.obs_properties_add_text)(
            props,
            PROP_HOST.as_ptr() as *const c_char,
            b"HTTP host\0".as_ptr() as *const c_char,
            OBS_TEXT_DEFAULT,
        );

        (api.obs_properties_add_int)(
            props,
            PROP_PORT.as_ptr() as *const c_char,
            b"HTTP port\0".as_ptr() as *const c_char,
            1,
            65535,
            1,
        );

        let p_note = (api.obs_properties_add_text)(
            props,
            PROP_LIVE_REBIND_NOTE.as_ptr() as *const c_char,
            b"Note: Changes to HTTP host and port apply immediately without restarting OBS Studio.\0"
                .as_ptr() as *const c_char,
            OBS_TEXT_INFO,
        );
        if !p_note.is_null() {
            if let Some(set_info_type) = api.obs_property_text_set_info_type {
                set_info_type(p_note, OBS_TEXT_INFO_NORMAL);
            }
            if let Some(set_wrap) = api.obs_property_text_set_info_word_wrap {
                set_wrap(p_note, true);
            }
        }

        props
    }))
    .unwrap_or(ptr::null_mut())
}

unsafe extern "C" fn source_update(data: *mut c_void, settings: *mut c_void) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        if data.is_null() || settings.is_null() {
            return;
        }
        let Some(api) = OBS_API.get() else {
            return;
        };
        let Some(ctx) = shared_ctx() else {
            return;
        };

        let ignore_browsers =
            (api.obs_data_get_bool)(settings, PROP_IGNORE_BROWSERS.as_ptr() as *const c_char);
        let prefer_dedicated_players =
            (api.obs_data_get_bool)(settings, PROP_PREFER_DEDICATED.as_ptr() as *const c_char);
        let interval =
            (api.obs_data_get_double)(settings, PROP_INTERVAL.as_ptr() as *const c_char);

        let host_ptr = (api.obs_data_get_string)(settings, PROP_HOST.as_ptr() as *const c_char);
        let host = if host_ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(host_ptr).to_string_lossy().into_owned()
        };

        let port_raw = (api.obs_data_get_int)(settings, PROP_PORT.as_ptr() as *const c_char);
        let port = if (1..=65535).contains(&port_raw) {
            port_raw as u16
        } else {
            Config::default().port
        };

        let allowed_players = read_string_array(api, settings, PROP_ALLOWED_PLAYERS);
        let ignored_players = read_string_array(api, settings, PROP_IGNORED_PLAYERS);

        let mut new_cfg = Config {
            host,
            port,
            interval,
            ignored_players,
            allowed_players,
            ignore_browsers,
            prefer_dedicated_players,
        };
        new_cfg.sanitize();

        if let Ok(mut guard) = ctx.config.write() {
            *guard = new_cfg.clone();
        }

        if let Err(err) = new_cfg.save() {
            tracing::warn!(error = %err, "Failed to save config.toml from OBS Settings UI");
        } else {
            tracing::info!("Saved obs-now-playing-api settings to config.toml");
        }

        let current_bind = ctx
            .active_bind
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| (String::new(), 0));
        let is_listening = ctx
            .server_status
            .read()
            .map(|s| matches!(*s, ServerStatus::Listening(_)))
            .unwrap_or(false);

        if current_bind != (new_cfg.host.clone(), new_cfg.port) || !is_listening {
            (ctx.rebind_fn)(new_cfg.host.clone(), new_cfg.port);
            let live_url = current_overlay_url(&ctx);
            let live_url_c = to_c_string_lossy(&live_url);
            (api.obs_data_set_string)(
                settings,
                PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
                live_url_c.as_ptr(),
            );
            let instance = &*(data as *const SourceInstance);
            if !instance.source.is_null() {
                if let Some(update_props) = api.obs_source_update_properties {
                    update_props(instance.source);
                }
            }
        } else {
            // Keep PROP_OVERLAY_URL_COPY read-only in effect by snapping back any manual edit.
            let live_url = current_overlay_url(&ctx);
            let live_url_c = to_c_string_lossy(&live_url);
            (api.obs_data_set_string)(
                settings,
                PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
                live_url_c.as_ptr(),
            );
        }

        (ctx.config_changed_fn)();
    }));
}

unsafe extern "C" fn open_settings_cb(source_ptr: *mut c_void) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        if source_ptr.is_null() {
            return;
        }
        let Some(api) = OBS_API.get() else {
            return;
        };
        if let Some(ctx) = shared_ctx() {
            (ctx.refresh_fn)();
            let live_url = current_overlay_url(&ctx);
            sync_overlay_url_copy_in_source(api, source_ptr, &live_url);
        }
        if let Some(update_props) = api.obs_source_update_properties {
            update_props(source_ptr);
        }
        (api.obs_frontend_open_source_properties)(source_ptr);
    }));
}

unsafe fn seed_obs_data_from_config(api: &ObsApi, cfg: &Config) -> *mut c_void {
    let data = (api.obs_data_create)();
    if data.is_null() {
        return ptr::null_mut();
    }

    let host_c = to_c_string_lossy(&cfg.host);
    let url_c = to_c_string_lossy(&build_display_overlay_url(&cfg.host, cfg.port));
    (api.obs_data_set_string)(
        data,
        PROP_OVERLAY_URL_COPY.as_ptr() as *const c_char,
        url_c.as_ptr(),
    );
    (api.obs_data_set_bool)(
        data,
        PROP_IGNORE_BROWSERS.as_ptr() as *const c_char,
        cfg.ignore_browsers,
    );
    (api.obs_data_set_bool)(
        data,
        PROP_PREFER_DEDICATED.as_ptr() as *const c_char,
        cfg.prefer_dedicated_players,
    );
    (api.obs_data_set_double)(
        data,
        PROP_INTERVAL.as_ptr() as *const c_char,
        cfg.interval,
    );
    (api.obs_data_set_string)(
        data,
        PROP_HOST.as_ptr() as *const c_char,
        host_c.as_ptr(),
    );
    (api.obs_data_set_int)(data, PROP_PORT.as_ptr() as *const c_char, cfg.port as i64);

    write_string_array(api, data, PROP_ALLOWED_PLAYERS, &cfg.allowed_players);
    write_string_array(api, data, PROP_IGNORED_PLAYERS, &cfg.ignored_players);

    data
}

/// Registers the hidden private settings source and adds `Tools → Now Playing API Settings`.
/// Returns `None` if OBS frontend/core symbols are unavailable (e.g. unit tests).
pub fn init(ctx: Arc<UiSharedContext>) -> Option<ObsUiHandle> {
    let api = unsafe { ObsApi::load()? };
    let api = OBS_API.get_or_init(|| api);

    let lock = SHARED_CTX.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = Some(ctx.clone());
    }

    let info = ObsSourceInfo {
        id: SOURCE_ID.as_ptr() as *const c_char,
        type_: OBS_SOURCE_TYPE_INPUT,
        output_flags: OBS_SOURCE_CAP_DISABLED,
        get_name: Some(source_get_name),
        create: Some(source_create),
        destroy: Some(source_destroy),
        get_width: Some(source_get_width),
        get_height: Some(source_get_height),
        get_defaults: Some(source_get_defaults),
        get_properties: Some(source_get_properties),
        update: Some(source_update),
    };

    unsafe {
        (api.obs_register_source_s)(&info, size_of::<ObsSourceInfo>());

        let cfg_snapshot = ctx
            .config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        let settings = seed_obs_data_from_config(api, &cfg_snapshot);
        let source = (api.obs_source_create_private)(
            SOURCE_ID.as_ptr() as *const c_char,
            SOURCE_NAME.as_ptr() as *const c_char,
            settings,
        );
        if !settings.is_null() {
            (api.obs_data_release)(settings);
        }

        if source.is_null() {
            tracing::warn!("obs_source_create_private returned null; Tools menu item skipped");
            return None;
        }

        (api.obs_frontend_add_tools_menu_item)(
            MENU_ITEM_NAME.as_ptr() as *const c_char,
            open_settings_cb,
            source,
        );

        Some(ObsUiHandle { source })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_server_status_ui_formats_wildcard_ipv6_and_bind_errors() {
        let (msg, kind) = format_server_status_ui(
            &("0.0.0.0".to_string(), 8080),
            &ServerStatus::Listening("0.0.0.0:8080".to_string()),
        );
        assert_eq!(kind, OBS_TEXT_INFO_NORMAL);
        assert!(msg.contains("http://127.0.0.1:8080/overlay"));
        assert!(msg.contains("0.0.0.0:8080"));

        let (msg_v6_wild, kind_v6_wild) = format_server_status_ui(
            &("::".to_string(), 8080),
            &ServerStatus::Listening("[::]:8080".to_string()),
        );
        assert_eq!(kind_v6_wild, OBS_TEXT_INFO_NORMAL);
        assert!(msg_v6_wild.contains("http://127.0.0.1:8080/overlay"));

        let (msg_v6, kind_v6) = format_server_status_ui(
            &("::1".to_string(), 8080),
            &ServerStatus::Listening("[::1]:8080".to_string()),
        );
        assert_eq!(kind_v6, OBS_TEXT_INFO_NORMAL);
        assert_eq!(msg_v6, "Overlay URL: http://[::1]:8080/overlay");

        let (msg_err, kind_err) = format_server_status_ui(
            &("127.0.0.1".to_string(), 8080),
            &ServerStatus::BindFailed {
                address: "127.0.0.1:8080".to_string(),
                error: "Address already in use".to_string(),
            },
        );
        assert_eq!(kind_err, OBS_TEXT_INFO_ERROR);
        assert!(msg_err.contains("127.0.0.1:8080"));
        assert!(msg_err.contains("Address already in use"));
    }

    #[test]
    fn build_display_overlay_url_handles_ipv4_wildcards_ipv6_and_ports() {
        assert_eq!(
            build_display_overlay_url("127.0.0.1", 8080),
            "http://127.0.0.1:8080/overlay"
        );
        assert_eq!(
            build_display_overlay_url("0.0.0.0", 9090),
            "http://127.0.0.1:9090/overlay"
        );
        assert_eq!(
            build_display_overlay_url("::", 8081),
            "http://127.0.0.1:8081/overlay"
        );
        assert_eq!(
            build_display_overlay_url("::1", 8080),
            "http://[::1]:8080/overlay"
        );
        assert_eq!(
            build_display_overlay_url("[::1]", 8123),
            "http://[::1]:8123/overlay"
        );
    }

    #[test]
    fn format_browser_source_result_covers_all_outcomes() {
        let created = format_browser_source_result(&BrowserSourceResult::Created {
            source_name: "Now Playing Overlay".into(),
            scene_name: "Main Scene".into(),
            width: 420,
            height: 136,
        });
        assert_eq!(created.info_type, OBS_TEXT_INFO_NORMAL);
        assert!(created.message.contains("420x136"));
        assert!(created.message.contains("Main Scene"));

        let updated = format_browser_source_result(&BrowserSourceResult::UpdatedExisting {
            source_name: "Now Playing Overlay".into(),
            scene_name: "Main Scene".into(),
        });
        assert_eq!(updated.info_type, OBS_TEXT_INFO_NORMAL);
        assert!(updated.message.contains("Updated"));

        let linked = format_browser_source_result(&BrowserSourceResult::UpdatedAndAddedToScene {
            source_name: "Now Playing Overlay".into(),
            scene_name: "BRB".into(),
        });
        assert_eq!(linked.info_type, OBS_TEXT_INFO_NORMAL);
        assert!(linked.message.contains("BRB"));

        let unavail = format_browser_source_result(&BrowserSourceResult::BrowserSourceUnavailable);
        assert_eq!(unavail.info_type, OBS_TEXT_INFO_WARNING);
        assert!(unavail.message.contains("obs-browser"));

        let no_scene = format_browser_source_result(&BrowserSourceResult::NoActiveScene);
        assert_eq!(no_scene.info_type, OBS_TEXT_INFO_WARNING);

        let conflict = format_browser_source_result(&BrowserSourceResult::NameConflict {
            source_name: "Now Playing Overlay".into(),
            existing_id: "text_ft2_source".into(),
        });
        assert_eq!(conflict.info_type, OBS_TEXT_INFO_WARNING);
        assert!(conflict.message.contains("text_ft2_source"));

        let api_err = format_browser_source_result(&BrowserSourceResult::ObsApiUnavailable(
            "Missing symbol".into(),
        ));
        assert_eq!(api_err.info_type, OBS_TEXT_INFO_ERROR);
    }
}
