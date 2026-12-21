//! OBS 33.0.3 header bindings and an explicit runtime loader. No link-time OBS dependency.
#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]
include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
pub mod loader;
mod video;
#[cfg(windows)]
mod windows_jpeg;
pub use loader::*;
pub use video::{
    encode_preview_bgr_jpeg_into, encode_preview_jpeg, encode_preview_jpeg_into,
    video_frame_non_black, video_frame_to_bgr_into, video_frame_to_rgb, video_frame_to_rgb_into,
    video_frame_watchdog,
};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn core_abi_matches_obs_33() {
        use std::mem::{align_of, offset_of, size_of};
        assert_eq!(MAX_AUDIO_MIXES, 6);
        assert_eq!(size_of::<vec2>(), 8);
        assert_eq!(align_of::<vec2>(), 4);
        assert_eq!(size_of::<obs_sceneitem_crop>(), 16);
        assert_eq!(size_of::<obs_transform_info>(), 44);
        assert_eq!(offset_of!(obs_transform_info, bounds), 32);
        assert_eq!(offset_of!(obs_transform_info, crop_to_bounds), 40);
    }
    #[test]
    fn missing_explicit_library_is_a_reported_error() {
        let path = std::env::temp_dir()
            .join("logiccut-phase1-deliberately-missing-runtime")
            .join("obs.dll");
        assert!(ObsLibrary::load(&path).is_err());
        assert!(ObsRuntimePaths::from_dll(&path).is_err());
    }
    #[test]
    #[cfg(windows)]
    fn installed_runtime_and_every_symbol() {
        let paths = ObsRuntimePaths::discover().unwrap();
        assert!(paths.dll.is_file());
        assert!(paths.core.is_dir());
        assert!(!paths.core_plugins().unwrap().is_empty());
        assert!(paths.data.is_dir());
        assert!(paths.legacy_plugins.is_dir());
        assert!(paths.droidcam_dll.is_file());
        assert!(paths.droidcam_data.is_dir());
        let lib = ObsLibrary::load_default().unwrap();
        assert!(lib.version_string().starts_with("33.0.3"));
        assert_eq!(lib.version(), (33 << 24) | 3);
        macro_rules! resolved {($($name:ident),*)=>{$(assert!(lib.optional.$name.is_some(),stringify!($name));)*}}
        resolved!(
            video_output_connect,
            video_output_disconnect,
            video_output_get_info,
            obs_add_raw_video_callback,
            obs_remove_raw_video_callback,
            obs_source_properties,
            obs_properties_first,
            obs_properties_get,
            obs_properties_destroy,
            obs_property_next,
            obs_property_name,
            obs_property_list_item_count,
            obs_property_list_item_name,
            obs_property_list_item_string,
            obs_property_button_clicked,
            obs_data_set_string,
            obs_data_set_int,
            obs_data_set_bool,
            obs_data_set_double,
            obs_source_create_private,
            obs_source_active,
            obs_source_showing,
            obs_source_get_width,
            obs_source_get_height
        );
        // No startup, GPU, module loading, device access, or interaction with obs64.exe.
        assert!(!unsafe { (lib.obs_initialized)() });
    }
}
