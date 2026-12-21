use std::{env, fs, path::PathBuf};

fn write_changed(path: impl AsRef<std::path::Path>, content: &str) {
    let path = path.as_ref();
    if fs::read_to_string(path).ok().as_deref() != Some(content) {
        fs::write(path, content).unwrap();
    }
}

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let include = root.join("libobs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Disabled optional CMake features remain undefined (the headers use #ifdef).
    write_changed(
        out.join("obsconfig.h"),
        r#"#pragma once
#define OBS_VERSION "33.0.3"
#define OBS_DATA_PATH ""
#define OBS_PLUGIN_PATH ""
#define OBS_INSTALL_PREFIX ""
#define OBS_PLUGIN_DESTINATION ""
#define OBS_RELEASE_CANDIDATE 0
#define OBS_BETA 0
#define HAVE_DBUS 0
#define HAVE_PULSEAUDIO 0
"#,
    );
    // LLVM's Windows intrin.h omits this MSVC helper used only by an OBS inline
    // utility. Declare its actual signature for parsing; no inline code is linked.
    write_changed(out.join("wrapper.h"), "#include <stdint.h>\n#ifdef _MSC_VER\nunsigned __int64 _udiv128(unsigned __int64, unsigned __int64, unsigned __int64, unsigned __int64*);\n#endif\n#include <obs.h>\n#include <util/platform.h>\n#include <media-io/media-remux.h>\n");
    println!(
        "cargo:rerun-if-changed={}",
        include.join("obsconfig.h.in").display()
    );
    println!("cargo:rerun-if-env-changed=LIBCLANG_PATH");
    bindgen::Builder::default()
        .header(out.join("wrapper.h").to_string_lossy())
        .clang_arg(format!("-I{}", out.display()))
        .clang_arg(format!("-I{}", include.display()))
        .allowlist_type("(obs_.*|gs_.*|video_.*|audio_.*|vec[234]|speaker_layout)")
        .allowlist_var("(OBS_.*|MAX_AUDIO_MIXES|VIDEO_.*|SPEAKERS_.*)")
        .allowlist_function("obs_.*")
        .allowlist_function("video_output_.*")
        .allowlist_function("audio_output_(connect|disconnect)")
        .allowlist_function(
            "(proc_handler_call|calldata_.*|bfree|os_cpu_usage_info_.*|os_get_proc_resident_size|media_remux_.*)",
        )
        .allowlist_function("base_(get|set)_log_handler")
        .prepend_enum_name(false)
        .layout_tests(true)
        .generate_comments(false)
        .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
        .generate()
        .expect("generate OBS 33 bindings with LLVM/libclang")
        .write_to_file(out.join("bindings.rs"))
        .unwrap();
}
