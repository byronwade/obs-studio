use crate::*;
use libloading::Library;
use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

/// Keep OBS's dependency directory registered until after its DLL is unloaded.
pub struct DllDirectory {
    #[cfg(windows)]
    cookie: *mut c_void,
}
#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn AddDllDirectory(path: *const u16) -> *mut c_void;
    fn RemoveDllDirectory(cookie: *mut c_void) -> i32;
}
// Windows treats directory cookies as process-wide opaque tokens.
unsafe impl Send for DllDirectory {}
unsafe impl Sync for DllDirectory {}
impl DllDirectory {
    pub fn add(path: &Path) -> Result<Self, LoadError> {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let cookie = unsafe { AddDllDirectory(wide.as_ptr()) };
            if cookie.is_null() {
                return Err(LoadError::Path(std::io::Error::last_os_error().to_string()));
            }
            Ok(Self { cookie })
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Ok(Self {})
        }
    }
}
impl Drop for DllDirectory {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            RemoveDllDirectory(self.cookie);
        }
    }
}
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
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ObsPluginDescriptor {
    pub name: String,
    pub dll_path: PathBuf,
    pub data_path: PathBuf,
    pub origin: String,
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
    pub plugins: Vec<ObsPluginDescriptor>,
}
impl ObsRuntimePaths {
    pub fn discover() -> Result<Self, LoadError> {
        Self::discover_with_extra(&[])
    }
    pub fn discover_with_extra(extra: &[PathBuf]) -> Result<Self, LoadError> {
        let dll = std::env::var_os("OBS_DLL_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\obs-studio\bin\64bit\obs.dll"));
        let mut paths = Self::from_dll(dll)?;
        let mut extras = extra.to_vec();
        if let Some(value) = std::env::var_os("OBS_EXTRA_PLUGIN_PATHS") {
            extras.extend(
                value
                    .to_string_lossy()
                    .split(';')
                    .filter(|p| !p.trim().is_empty())
                    .map(PathBuf::from),
            );
        }
        paths.scan_plugins(&extras);
        Ok(paths)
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
        let mut paths = Self {
            plugins: vec![],
            core: root.join("core"),
            data: root.join("data"),
            legacy_plugins: root.join("obs-plugins/64bit"),
            droidcam_dll: droid.join("bin/64bit/droidcam-obs.dll"),
            droidcam_data: droid.join("data"),
            root,
            dll,
        };
        paths.scan_plugins(&[]);
        Ok(paths)
    }
    pub fn scan_plugins(&mut self, extra: &[PathBuf]) {
        let mut plugins = Vec::new();
        fn scan(bin: &Path, data: &Path, origin: &str, out: &mut Vec<ObsPluginDescriptor>) {
            if let Ok(entries) = std::fs::read_dir(bin) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file()
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
                    {
                        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                        let data_path =
                            PathBuf::from(data.to_string_lossy().replace("%module%", &name));
                        out.push(ObsPluginDescriptor {
                            name,
                            dll_path: path,
                            data_path,
                            origin: origin.into(),
                        });
                    }
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(&self.core) {
            for entry in entries.flatten().filter(|e| e.path().is_dir()) {
                let name = entry.file_name();
                let installed = self.data.join("obs-plugins").join(&name);
                let local = entry.path().join("data");
                scan(
                    &entry.path(),
                    if local.is_dir() { &local } else { &installed },
                    "core",
                    &mut plugins,
                );
            }
        }
        scan(
            &self.legacy_plugins,
            &self.data.join("obs-plugins/%module%"),
            "legacy",
            &mut plugins,
        );
        for (root, origin) in [
            (
                PathBuf::from(
                    std::env::var_os("PROGRAMDATA").unwrap_or_else(|| r"C:\ProgramData".into()),
                )
                .join("obs-studio/plugins"),
                "system",
            ),
            (
                PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
                    .join("obs-studio/plugins"),
                "user",
            ),
        ] {
            if let Ok(entries) = std::fs::read_dir(root) {
                for entry in entries.flatten().filter(|e| e.path().is_dir()) {
                    scan(
                        &entry.path().join("bin/64bit"),
                        &entry.path().join("data"),
                        origin,
                        &mut plugins,
                    );
                }
            }
        }
        for path in extra {
            scan(path, &path.join("data/%module%"), "extra", &mut plugins);
            scan(
                &path.join("bin/64bit"),
                &path.join("data"),
                "extra",
                &mut plugins,
            );
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten().filter(|e| e.path().is_dir()) {
                    scan(
                        &entry.path().join("bin/64bit"),
                        &entry.path().join("data"),
                        "extra",
                        &mut plugins,
                    );
                }
            }
        }
        plugins.sort_by_key(|p| p.dll_path.to_string_lossy().to_lowercase());
        plugins.dedup_by(|a, b| {
            a.dll_path
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.dll_path.to_string_lossy())
        });
        self.plugins = plugins;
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
macro_rules! api {    ($(fn $name:ident($($arg:ty),*) -> $ret:ty;)*) => {                $(const _: unsafe extern "C" fn($($arg),*) -> $ret = crate::$name;)*                pub struct ObsLibrary {            _library: Library,            _dll_directory: DllDirectory,            pub optional: OptionalObsApi,            $(pub $name: unsafe extern "C" fn($($arg),*) -> $ret,)*        }        impl ObsLibrary {            pub fn load(path: impl AsRef<Path>) -> Result<Self, LoadError> {                                let path = path.as_ref().canonicalize().map_err(|e| LoadError::Path(e.to_string()))?;                let dll_directory = DllDirectory::add(path.parent().unwrap())?; unsafe {                    #[cfg(windows)]                    let library: Library = libloading::os::windows::Library::load_with_flags(&path, 0x100 | 0x1000)?.into();                    #[cfg(not(windows))]                    let library = Library::new(&path)?;                    $(let $name = *library.get::<unsafe extern "C" fn($($arg),*) -> $ret>(concat!(stringify!($name), "\0").as_bytes())?;)*                    Ok(Self { optional: OptionalObsApi::load(&library), _library: library, _dll_directory: dll_directory, $($name,)* })                }            }        }    }}
api! {    fn obs_get_version() -> u32;    fn obs_get_version_string() -> *const c_char;    fn obs_startup(*const c_char, *const c_char, *mut profiler_name_store_t) -> bool;    fn base_get_log_handler(*mut log_handler_t, *mut *mut c_void) -> ();    fn base_set_log_handler(log_handler_t, *mut c_void) -> ();    fn obs_shutdown() -> ();    fn obs_initialized() -> bool;    fn obs_add_data_path(*const c_char) -> ();    fn obs_add_module_path(*const c_char, *const c_char) -> ();    fn obs_load_all_modules() -> ();    fn obs_post_load_modules() -> ();    fn obs_open_module(*mut *mut obs_module_t, *const c_char, *const c_char) -> i32;    fn obs_init_module(*mut obs_module_t) -> bool;    fn obs_reset_video(*mut obs_video_info) -> i32;    fn obs_reset_audio(*const obs_audio_info) -> bool;    fn obs_get_video() -> *mut video_t;    fn obs_get_audio() -> *mut audio_t;    fn obs_scene_create(*const c_char) -> *mut obs_scene_t;    fn obs_scene_release(*mut obs_scene_t) -> ();    fn obs_scene_add(*mut obs_scene_t, *mut obs_source_t) -> *mut obs_sceneitem_t;    fn obs_scene_get_source(*const obs_scene_t) -> *mut obs_source_t;    fn obs_sceneitem_set_pos(*mut obs_sceneitem_t, *const vec2) -> ();    fn obs_sceneitem_set_scale(*mut obs_sceneitem_t, *const vec2) -> ();    fn obs_sceneitem_set_rot(*mut obs_sceneitem_t, f32) -> ();    fn obs_sceneitem_set_crop(*mut obs_sceneitem_t, *const obs_sceneitem_crop) -> ();    fn obs_sceneitem_set_bounds(*mut obs_sceneitem_t, *const vec2) -> ();    fn obs_sceneitem_set_bounds_type(*mut obs_sceneitem_t, obs_bounds_type) -> ();    fn obs_sceneitem_set_visible(*mut obs_sceneitem_t, bool) -> bool;    fn obs_sceneitem_set_order_position(*mut obs_sceneitem_t, i32) -> ();    fn obs_source_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_source_t;    fn obs_source_release(*mut obs_source_t) -> ();    fn obs_source_get_name(*const obs_source_t) -> *const c_char;    fn obs_source_get_id(*const obs_source_t) -> *const c_char;    fn obs_source_get_output_flags(*const obs_source_t) -> u32;    fn obs_volmeter_create(obs_fader_type) -> *mut obs_volmeter_t;    fn obs_volmeter_destroy(*mut obs_volmeter_t) -> ();    fn obs_volmeter_attach_source(*mut obs_volmeter_t, *mut obs_source_t) -> bool;    fn obs_volmeter_detach_source(*mut obs_volmeter_t) -> ();    fn obs_volmeter_add_callback(*mut obs_volmeter_t, obs_volmeter_updated_t, *mut c_void) -> ();    fn obs_volmeter_remove_callback(*mut obs_volmeter_t, obs_volmeter_updated_t, *mut c_void) -> ();    fn obs_source_filter_add(*mut obs_source_t, *mut obs_source_t) -> ();    fn obs_source_get_filter_by_name(*mut obs_source_t, *const c_char) -> *mut obs_source_t;    fn obs_source_filter_remove(*mut obs_source_t, *mut obs_source_t) -> ();    fn obs_source_update(*mut obs_source_t, *mut obs_data_t) -> ();    fn obs_source_set_audio_mixers(*mut obs_source_t, u32) -> ();    fn obs_source_set_volume(*mut obs_source_t, f32) -> ();    fn obs_source_set_muted(*mut obs_source_t, bool) -> ();    fn obs_source_set_sync_offset(*mut obs_source_t, i64) -> ();    fn obs_set_output_source(u32, *mut obs_source_t) -> ();    fn obs_data_create() -> *mut obs_data_t;    fn obs_data_create_from_json(*const c_char) -> *mut obs_data_t;    fn obs_data_get_json(*mut obs_data_t) -> *const c_char;    fn obs_data_release(*mut obs_data_t) -> ();    fn obs_output_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_output_t;    fn obs_output_start(*mut obs_output_t) -> bool;    fn obs_output_stop(*mut obs_output_t) -> ();    fn obs_output_force_stop(*mut obs_output_t) -> ();    fn obs_output_active(*const obs_output_t) -> bool;    fn obs_output_get_last_error(*mut obs_output_t) -> *const c_char;    fn obs_output_release(*mut obs_output_t) -> ();    fn obs_wait_for_destroy_queue() -> bool;    fn obs_output_set_video_encoder(*mut obs_output_t, *mut obs_encoder_t) -> ();    fn obs_output_set_audio_encoder(*mut obs_output_t, *mut obs_encoder_t, usize) -> ();    fn obs_video_encoder_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_encoder_t;    fn obs_audio_encoder_create(*const c_char, *const c_char, *mut obs_data_t, usize, *mut obs_data_t) -> *mut obs_encoder_t;    fn obs_encoder_set_video(*mut obs_encoder_t, *mut video_t) -> ();    fn obs_encoder_set_audio(*mut obs_encoder_t, *mut audio_t) -> ();    fn obs_encoder_release(*mut obs_encoder_t) -> ();}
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
/// The OBS frontend owns a process-lifetime RTWorkQ startup reference. Hosts
/// must do the same: WASAPI can otherwise lose its queue when a video capture
/// source releases Media Foundation, then stall both capture and shutdown.
#[cfg(windows)]
struct RealTimeWorkQueue {
    _library: Library,
    shutdown: unsafe extern "system" fn() -> i32,
}
#[cfg(windows)]
impl RealTimeWorkQueue {
    fn start() -> Result<Self, LoadError> {
        unsafe {
            let library: Library =
                libloading::os::windows::Library::load_with_flags("RTWorkQ.dll", 0x800)?.into();
            let startup = *library.get::<unsafe extern "system" fn() -> i32>(b"RtwqStartup\0")?;
            let shutdown = *library.get::<unsafe extern "system" fn() -> i32>(b"RtwqShutdown\0")?;
            let result = startup();
            if result < 0 {
                return Err(LoadError::Path(format!(
                    "RTWorkQ startup failed: {result:#x}"
                )));
            }
            Ok(Self {
                _library: library,
                shutdown,
            })
        }
    }
}
#[cfg(windows)]
impl Drop for RealTimeWorkQueue {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
        }
    }
}
pub struct ObsSession {
    #[cfg(windows)]
    _work_queue: RealTimeWorkQueue,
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
        #[cfg(windows)]
        let work_queue = RealTimeWorkQueue::start()?;
        let mut previous_log_handler = None;
        let mut previous_log_param = std::ptr::null_mut();
        unsafe {
            (library.base_get_log_handler)(&mut previous_log_handler, &mut previous_log_param);
            let locale = CString::new("en-US").unwrap();
            // Isolate plugin persistence from the user's running OBS profile.
            let config =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/obs-module-config");
            std::fs::create_dir_all(&config).map_err(|e| LoadError::Path(e.to_string()))?;
            let config = CString::new(config.to_string_lossy().replace('\\', "/")).unwrap();
            (library.base_set_log_handler)(Some(stderr_log), std::ptr::null_mut());
            if !(library.obs_startup)(locale.as_ptr(), config.as_ptr(), std::ptr::null_mut()) {
                (library.base_set_log_handler)(previous_log_handler, previous_log_param);
                return Err(LoadError::Startup);
            }
        }
        Ok(Self {
            #[cfg(windows)]
            _work_queue: work_queue,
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
        let trace = std::env::var_os("LOGICCUT_CLEANUP_TRACE").is_some();
        if trace {
            eprintln!("cleanup: obs shutdown begin");
        }
        unsafe {
            (self.library.obs_shutdown)();
            if trace {
                eprintln!("cleanup: obs shutdown done");
            }
            (self.library.base_set_log_handler)(self.previous_log_handler, self.previous_log_param);
        }
    }
}
unsafe extern "C" fn stderr_log(
    level: i32,
    message: *const c_char,
    args: va_list,
    _param: *mut c_void,
) {
    use std::io::Write;
    if !message.is_null() {
        #[cfg(windows)]
        if std::env::var("LOGICCUT_OBS_LOG").as_deref() == Ok("1") {
            let mut buffer = [0u8; 8192];
            if let Ok(crt) = Library::new("msvcrt.dll") {
                type Format =
                    unsafe extern "C" fn(*mut c_char, usize, *const c_char, va_list) -> i32;
                if let Ok(format) = crt.get::<Format>(b"_vsnprintf\0") {
                    format(buffer.as_mut_ptr().cast(), buffer.len() - 1, message, args);
                }
            }
            let end = buffer
                .iter()
                .position(|b| *b == 0)
                .unwrap_or(buffer.len() - 1);
            let _ = writeln!(
                std::io::stderr().lock(),
                "[libobs:{level}] {}",
                String::from_utf8_lossy(&buffer[..end])
            );
            return;
        }
        let _ = writeln!(
            std::io::stderr().lock(),
            "[libobs:{level}] native event (details suppressed)"
        );
    }
}
macro_rules! optional_api {
    ($(fn $name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        $(const _: unsafe extern "C" fn($($arg),*) -> $ret = crate::$name;)*
        pub struct OptionalObsApi { $(pub $name: Option<unsafe extern "C" fn($($arg),*) -> $ret>,)* }
        impl OptionalObsApi {
            unsafe fn load(library: &Library) -> Self {
                Self { $($name: library.get::<unsafe extern "C" fn($($arg),*) -> $ret>(concat!(stringify!($name), "\0").as_bytes()).ok().map(|s|*s),)* }
            }
        }
    }
}
optional_api! {
    fn obs_set_video_levels(f32, f32) -> ();
    fn obs_get_video_sdr_white_level() -> f32;
    fn obs_get_video_hdr_nominal_peak_level() -> f32;
    fn obs_add_raw_video_callback(*const video_scale_info, Option<unsafe extern "C" fn(*mut c_void, *mut video_data)>, *mut c_void) -> ();
    fn obs_remove_raw_video_callback(Option<unsafe extern "C" fn(*mut c_void, *mut video_data)>, *mut c_void) -> ();
    fn video_output_connect(*mut video_t, *const video_scale_info, Option<unsafe extern "C" fn(*mut c_void, *mut video_data)>, *mut c_void) -> bool;
    fn video_output_disconnect(*mut video_t, Option<unsafe extern "C" fn(*mut c_void, *mut video_data)>, *mut c_void) -> ();
    fn video_output_get_info(*const video_t) -> *const video_output_info;
    fn obs_properties_first(*mut obs_properties_t) -> *mut obs_property_t;
    fn obs_property_next(*mut *mut obs_property_t) -> bool;
    fn obs_property_name(*mut obs_property_t) -> *const c_char;
    fn obs_property_get_type(*mut obs_property_t) -> obs_property_type;
    fn obs_property_list_item_count(*mut obs_property_t) -> usize;
    fn obs_property_list_item_name(*mut obs_property_t, usize) -> *const c_char;
    fn obs_property_list_item_string(*mut obs_property_t, usize) -> *const c_char;
    fn obs_data_set_string(*mut obs_data_t, *const c_char, *const c_char) -> ();
    fn obs_data_set_int(*mut obs_data_t, *const c_char, i64) -> ();
    fn obs_data_set_bool(*mut obs_data_t, *const c_char, bool) -> ();
    fn obs_data_set_double(*mut obs_data_t, *const c_char, f64) -> ();
    fn obs_source_create_private(*const c_char, *const c_char, *mut obs_data_t) -> *mut obs_source_t;
    fn obs_source_active(*const obs_source_t) -> bool;
    fn obs_source_showing(*const obs_source_t) -> bool;
    fn obs_source_get_width(*mut obs_source_t) -> u32;
    fn obs_source_get_height(*mut obs_source_t) -> u32;
    fn obs_sceneitem_get_info2(*const obs_sceneitem_t, *mut obs_transform_info) -> ();
    fn obs_sceneitem_get_crop(*const obs_sceneitem_t, *mut obs_sceneitem_crop) -> ();
    fn obs_sceneitem_visible(*const obs_sceneitem_t) -> bool;
    fn obs_sceneitem_get_order_position(*mut obs_sceneitem_t) -> i32;

    fn obs_source_get_settings(*const obs_source_t) -> *mut obs_data_t;
    fn obs_data_get_bool(*mut obs_data_t, *const c_char) -> bool;

    fn obs_source_properties(*const obs_source_t) -> *mut obs_properties_t;
    fn obs_properties_destroy(*mut obs_properties_t) -> ();
    fn obs_properties_get(*mut obs_properties_t, *const c_char) -> *mut obs_property_t;
    fn obs_property_modified(*mut obs_property_t, *mut obs_data_t) -> bool;
    fn obs_property_button_clicked(*mut obs_property_t, *mut c_void) -> bool;

    fn media_remux_job_create(*mut media_remux_job_t, *const c_char, *const c_char) -> bool;
    fn media_remux_job_process(media_remux_job_t, media_remux_progress_callback, *mut c_void) -> bool;
    fn media_remux_job_destroy(media_remux_job_t) -> ();
    fn obs_scene_find_source_recursive(*mut obs_scene_t, *const c_char) -> *mut obs_sceneitem_t;

    fn obs_output_update(*mut obs_output_t, *mut obs_data_t) -> ();

    fn obs_load_all_modules2(*mut obs_module_failure_info) -> ();
    fn obs_enum_source_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_input_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_filter_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_transition_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_encoder_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_output_types(usize, *mut *const c_char) -> bool;
    fn obs_enum_service_types(usize, *mut *const c_char) -> bool;
    fn obs_get_active_fps() -> f64;
    fn obs_get_total_frames() -> u32;
    fn obs_get_lagged_frames() -> u32;
    fn obs_source_update(*mut obs_source_t, *mut obs_data_t) -> ();
    fn obs_source_set_monitoring_type(*mut obs_source_t, obs_monitoring_type) -> ();
    fn obs_source_set_sync_offset(*mut obs_source_t, i64) -> ();
    fn obs_source_set_flags(*mut obs_source_t, u32) -> ();
    fn obs_source_get_flags(*const obs_source_t) -> u32;
    fn obs_source_filter_remove(*mut obs_source_t, *mut obs_source_t) -> ();
    fn obs_source_set_enabled(*mut obs_source_t, bool) -> ();
    fn obs_sceneitem_set_locked(*mut obs_sceneitem_t, bool) -> bool;
    fn obs_sceneitem_set_order_position(*mut obs_sceneitem_t, i32) -> ();
    fn obs_sceneitem_set_alignment(*mut obs_sceneitem_t, u32) -> ();
    fn obs_sceneitem_set_bounds_alignment(*mut obs_sceneitem_t, u32) -> ();
    fn obs_set_audio_monitoring_device(*const c_char, *const c_char) -> bool;
    fn obs_transition_start(*mut obs_source_t, obs_transition_mode, u32, *mut obs_source_t) -> bool;
    fn obs_transition_set(*mut obs_source_t, *mut obs_source_t) -> ();
    fn obs_transition_force_stop(*mut obs_source_t) -> ();
    fn obs_scene_add_group(*mut obs_scene_t, *const c_char) -> *mut obs_sceneitem_t;
    fn obs_sceneitem_group_add_item(*mut obs_sceneitem_t, *mut obs_sceneitem_t) -> ();
    fn obs_sceneitem_get_source(*const obs_sceneitem_t) -> *mut obs_source_t;
    fn obs_scene_from_source(*const obs_source_t) -> *mut obs_scene_t;
    fn obs_scene_find_source(*mut obs_scene_t, *const c_char) -> *mut obs_sceneitem_t;
    fn obs_source_get_ref(*mut obs_source_t) -> *mut obs_source_t;
    fn obs_get_source_by_name(*const c_char) -> *mut obs_source_t;
    fn obs_load_sources(*mut obs_data_array_t, obs_load_source_cb, *mut c_void) -> ();
    fn obs_data_get_array(*mut obs_data_t, *const c_char) -> *mut obs_data_array_t;
    fn obs_data_array_release(*mut obs_data_array_t) -> ();
    fn obs_service_create(*const c_char, *const c_char, *mut obs_data_t, *mut obs_data_t) -> *mut obs_service_t;
    fn obs_service_release(*mut obs_service_t) -> ();
    fn obs_service_get_ref(*mut obs_service_t) -> *mut obs_service_t;
    fn obs_source_remove(*mut obs_source_t) -> ();
    fn obs_output_set_service(*mut obs_output_t, *mut obs_service_t) -> ();
    fn obs_output_set_media(*mut obs_output_t, *mut video_t, *mut audio_t) -> ();
    fn obs_output_get_frames_dropped(*const obs_output_t) -> i32;
    fn obs_output_get_total_bytes(*const obs_output_t) -> u64;
    fn obs_output_get_total_frames(*const obs_output_t) -> i32;
    fn obs_view_create() -> *mut obs_view_t;
    fn obs_view_destroy(*mut obs_view_t) -> ();
    fn obs_view_set_source(*mut obs_view_t,u32,*mut obs_source_t) -> ();
    fn obs_view_add(*mut obs_view_t) -> *mut video_t;
    fn obs_view_remove(*mut obs_view_t) -> ();
    fn obs_register_output_s(*const obs_output_info, usize) -> ();
    fn obs_output_begin_data_capture(*mut obs_output_t,u32) -> bool;
    fn obs_output_end_data_capture(*mut obs_output_t) -> ();
    fn obs_output_get_proc_handler(*const obs_output_t) -> *mut proc_handler_t;
    fn proc_handler_call(*mut proc_handler_t, *const c_char, *mut calldata_t) -> bool;
    fn calldata_get_string(*const calldata_t, *const c_char, *mut *const c_char) -> bool;
    fn bfree(*mut c_void) -> ();
    fn os_cpu_usage_info_start() -> *mut os_cpu_usage_info_t;
    fn os_cpu_usage_info_query(*mut os_cpu_usage_info_t) -> f64;
    fn os_cpu_usage_info_destroy(*mut os_cpu_usage_info_t) -> ();
    fn os_get_proc_resident_size() -> u64;
    fn obs_hotkey_register_frontend(*const c_char, *const c_char, obs_hotkey_func, *mut c_void) -> obs_hotkey_id;
    fn obs_hotkey_unregister(obs_hotkey_id) -> ();
    fn obs_hotkey_load_bindings(obs_hotkey_id, *mut obs_key_combination_t, usize) -> ();
    fn obs_key_from_name(*const c_char) -> obs_key_t;
    fn obs_source_get_proc_handler(*const obs_source_t) -> *mut proc_handler_t;

}

impl OptionalObsApi {
    /// OBS 33 exports obs_property_list_item_count, not obs_property_list_count.
    pub unsafe fn obs_property_list_count(&self, property: *mut obs_property_t) -> Option<usize> {
        self.obs_property_list_item_count
            .map(|count| count(property))
    }
}
