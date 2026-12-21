use crate::*;
use libloading::Library;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("OBS runtime: {0}")]
    Library(#[from] libloading::Error),
    #[error("OBS runtime path: {0}")]
    Path(String),
    #[error("OBS is already initialized or owned by another session in this process")]
    Busy,
    #[error("obs_startup failed")]
    Startup,
}

#[derive(Clone, Debug)]
pub struct ObsRuntimePaths {
    pub dll: PathBuf,
    pub root: PathBuf,
    pub core: PathBuf,
    pub data: PathBuf,
    pub legacy_plugins: PathBuf,
    pub droidcam_dll: PathBuf,
    pub droidcam_data: PathBuf,
}
impl ObsRuntimePaths {
    pub fn discover() -> Result<Self, LoadError> {
        let dll = std::env::var_os("OBS_DLL_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\obs-studio\bin\64bit\obs.dll"));
        Self::from_dll(dll)
    }
    pub fn from_dll(dll: impl Into<PathBuf>) -> Result<Self, LoadError> {
        let dll = dll
            .into()
            .canonicalize()
            .map_err(|e| LoadError::Path(e.to_string()))?;
        let root = dll
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .ok_or_else(|| LoadError::Path("expected <root>/bin/64bit/obs.dll".into()))?
            .to_path_buf();
        let droid = PathBuf::from(r"C:\ProgramData\obs-studio\plugins\droidcam-obs");
        Ok(Self {
            core: root.join("core"),
            data: root.join("data"),
            legacy_plugins: root.join("obs-plugins/64bit"),
            droidcam_dll: droid.join("bin/64bit/droidcam-obs.dll"),
            droidcam_data: droid.join("data"),
            root,
            dll,
        })
    }
    pub fn core_plugins(&self) -> Result<Vec<PathBuf>, std::io::Error> {
        let mut result = Vec::new();
        for dir in std::fs::read_dir(&self.core)? {
            let dir = dir?;
            let dll = dir.path().join(dir.file_name()).with_extension("dll");
            if dll.is_file() {
                result.push(dll);
            }
        }
        result.sort();
        Ok(result)
    }
}

macro_rules! api {
    ($(fn $name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        // Type-check every runtime symbol against the generated OBS header ABI.
        $(const _: unsafe extern "C" fn($($arg),*) -> $ret = crate::$name;)*
        /// All function pointers are valid while this library (or an owning session) lives.
        pub struct ObsLibrary {
            _library: Library,
            $(pub $name: unsafe extern "C" fn($($arg),*) -> $ret,)*
        }
        impl ObsLibrary {
            pub fn load(path: impl AsRef<Path>) -> Result<Self, LoadError> {
                // Use an absolute path and DLL_LOAD_DIR for OBS's private dependencies.
                let path = path.as_ref().canonicalize().map_err(|e| LoadError::Path(e.to_string()))?;
                unsafe {
                    #[cfg(windows)]
                    let library: Library = libloading::os::windows::Library::load_with_flags(&path, 0x100 | 0x1000)?.into();
                    #[cfg(not(windows))]
                    let library = Library::new(&path)?;
                    $(let $name = *library.get::<unsafe extern "C" fn($($arg),*) -> $ret>(concat!(stringify!($name), "\0").as_bytes())?;)*
                    Ok(Self { _library: library, $($name,)* })
                }
            }
        }
    }
}
api! {
    fn obs_get_version() -> u32;
    fn obs_get_version_string() -> *const c_char;
    fn obs_startup(*const c_char, *const c_char, *mut profiler_name_store_t) -> bool;
    fn base_get_log_handler(*mut log_handler_t, *mut *mut c_void) -> ();
    fn base_set_log_handler(log_handler_t, *mut c_void) -> ();
    fn obs_shutdown() -> ();
    fn obs_initialized() -> bool;
    fn obs_add_data_path(*const c_char) -> ();
    fn obs_add_module_path(*const c_char, *const c_char) -> ();
    fn obs_load_all_modules() -> ();
    fn obs_post_load_modules() -> ();
    fn obs_open_module(*mut *mut obs_module_t, *const c_char, *const c_char) -> i32;
    fn obs_init_module(*mut obs_module_t) -> bool;
    fn obs_reset_video(*mut obs_video_info) -> i32;
    fn obs_reset_audio(*const obs_audio_info) -> bool;
    fn obs_get_video() -> *mut video_t;
    fn obs_get_audio() -> *mut audio_t;
    fn obs_scene_create(*const c_char) -> *mut obs_scene_t;
    fn obs_scene_release(*mut obs_scene_t) -> ();
    fn obs_scene_add(*mut obs_scene_t, *mut obs_source_t) -> *mut obs_sceneitem_t;
    fn obs_scene_get_source(*const obs_scene_t) -> *mut obs_source_t;
    fn obs_sceneitem_set_pos(*mut obs_sceneitem_t, *const vec2) -> ();
    fn obs_sceneitem_set_scale(*mut obs_sceneitem_t, *const vec2) -> ();
    fn obs_sceneitem_set_rot(*mut obs_sceneitem_t, f32) -> ();
    fn obs_sceneitem_set_crop(*mut obs_sceneitem_t, *const obs_sceneitem_crop) -> ();
    fn obs_sceneitem_set_bounds(*mut obs_sceneitem_t, *const vec2) -> ();
    fn obs_sceneitem_set_bounds_type(*mut obs_sceneitem_t, obs_bounds_type) -> ();
    fn obs_sceneitem_set_visible(*mut obs_sceneitem_t, bool) -> bool;
    fn obs_sceneitem_set_order_position(*mut obs_sceneitem_t, i32) -> ();
    fn obs_source_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_source_t;
    fn obs_source_release(*mut obs_source_t) -> ();
    fn obs_source_get_name(*const obs_source_t) -> *const c_char;
    fn obs_source_get_id(*const obs_source_t) -> *const c_char;
    fn obs_source_get_output_flags(*const obs_source_t) -> u32;
    fn obs_volmeter_create(obs_fader_type) -> *mut obs_volmeter_t;
    fn obs_volmeter_destroy(*mut obs_volmeter_t) -> ();
    fn obs_volmeter_attach_source(*mut obs_volmeter_t, *mut obs_source_t) -> bool;
    fn obs_volmeter_detach_source(*mut obs_volmeter_t) -> ();
    fn obs_volmeter_add_callback(*mut obs_volmeter_t, obs_volmeter_updated_t, *mut c_void) -> ();
    fn obs_volmeter_remove_callback(*mut obs_volmeter_t, obs_volmeter_updated_t, *mut c_void) -> ();
    fn obs_source_filter_add(*mut obs_source_t, *mut obs_source_t) -> ();
    fn obs_source_get_filter_by_name(*mut obs_source_t, *const c_char) -> *mut obs_source_t;
    fn obs_source_filter_remove(*mut obs_source_t, *mut obs_source_t) -> ();
    fn obs_source_update(*mut obs_source_t, *mut obs_data_t) -> ();
    fn obs_source_set_audio_mixers(*mut obs_source_t, u32) -> ();
    fn obs_source_set_volume(*mut obs_source_t, f32) -> ();
    fn obs_source_set_muted(*mut obs_source_t, bool) -> ();
    fn obs_source_set_sync_offset(*mut obs_source_t, i64) -> ();
    fn obs_set_output_source(u32, *mut obs_source_t) -> ();
    fn obs_data_create() -> *mut obs_data_t;
    fn obs_data_create_from_json(*const c_char) -> *mut obs_data_t;
    fn obs_data_get_json(*mut obs_data_t) -> *const c_char;
    fn obs_data_release(*mut obs_data_t) -> ();
    fn obs_output_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_output_t;
    fn obs_output_start(*mut obs_output_t) -> bool;
    fn obs_output_stop(*mut obs_output_t) -> ();
    fn obs_output_force_stop(*mut obs_output_t) -> ();
    fn obs_output_active(*const obs_output_t) -> bool;
    fn obs_output_get_last_error(*mut obs_output_t) -> *const c_char;
    fn obs_output_release(*mut obs_output_t) -> ();
    fn obs_wait_for_destroy_queue() -> bool;
    fn obs_output_set_video_encoder(*mut obs_output_t, *mut obs_encoder_t) -> ();
    fn obs_output_set_audio_encoder(*mut obs_output_t, *mut obs_encoder_t, usize) -> ();
    fn obs_video_encoder_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_encoder_t;
    fn obs_audio_encoder_create(*const c_char, *const c_char, *mut obs_data_t, usize, *mut obs_data_t) -> *mut obs_encoder_t;
    fn obs_encoder_set_video(*mut obs_encoder_t, *mut video_t) -> ();
    fn obs_encoder_set_audio(*mut obs_encoder_t, *mut audio_t) -> ();
    fn obs_encoder_release(*mut obs_encoder_t) -> ();
}
impl ObsLibrary {
    pub fn load_default() -> Result<Self, LoadError> {
        Self::load(ObsRuntimePaths::discover()?.dll)
    }
    pub fn version(&self) -> u32 {
        unsafe { (self.obs_get_version)() }
    }
    pub fn version_string(&self) -> String {
        unsafe {
            CStr::from_ptr((self.obs_get_version_string)())
                .to_string_lossy()
                .into_owned()
        }
    }
}

static SESSION_LOCK: Mutex<()> = Mutex::new(());
/// Owns libobs in this process only. Thread-affine; never shuts down somebody else's session.
pub struct ObsSession {
    library: Arc<ObsLibrary>,
    _guard: MutexGuard<'static, ()>,
    previous_log_handler: log_handler_t,
    previous_log_param: *mut c_void,
}
impl ObsSession {
    pub fn start(library: Arc<ObsLibrary>) -> Result<Self, LoadError> {
        let guard = SESSION_LOCK.try_lock().map_err(|_| LoadError::Busy)?;
        unsafe {
            if (library.obs_initialized)() {
                return Err(LoadError::Busy);
            }
        }
        let mut previous_log_handler = None;
        let mut previous_log_param = std::ptr::null_mut();
        unsafe {
            (library.base_get_log_handler)(&mut previous_log_handler, &mut previous_log_param);
            (library.base_set_log_handler)(Some(stderr_log), std::ptr::null_mut());
            let locale = CString::new("en-US").unwrap();
            if !(library.obs_startup)(locale.as_ptr(), std::ptr::null(), std::ptr::null_mut()) {
                (library.base_set_log_handler)(previous_log_handler, previous_log_param);
                return Err(LoadError::Startup);
            }
        }
        Ok(Self {
            library,
            _guard: guard,
            previous_log_handler,
            previous_log_param,
        })
    }
    pub fn library(&self) -> &ObsLibrary {
        &self.library
    }
}
impl Drop for ObsSession {
    fn drop(&mut self) {
        unsafe {
            (self.library.obs_shutdown)();
            (self.library.base_set_log_handler)(self.previous_log_handler, self.previous_log_param);
        }
    }
}

// Native libobs logs must never corrupt the MCP stdout transport. Leave varargs
// untouched: printing the format template is portable across C runtime versions.
unsafe extern "C" fn stderr_log(
    level: i32,
    message: *const c_char,
    _args: va_list,
    _param: *mut c_void,
) {
    use std::io::Write;
    if !message.is_null() {
        let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
        let _ = writeln!(std::io::stderr().lock(), "[libobs:{level}] {message}");
    }
}
