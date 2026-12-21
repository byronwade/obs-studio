# LogicCut Studio

A native six-room production studio on the OBS **33.0.3** API, with Rust control, MCP tools, local OAuth AI, and LogicCut processing. All changes are confined to this directory; upstream OBS remains unchanged.

## Verify

On this Windows/MSVC machine with the installed OBS runtime and LLVM:

```powershell
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
Set-Location 'C:\Users\bcw19\Documents\Codex\logiccut-obs-studio\ai-harness'
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
python scripts/verify_ui.py
```

Build with `cargo build --release --bin logiccut-studio`, then run `target/release/logiccut-studio.exe`. The offline UI bundles Inter, Geist Mono, and inline SVG icons. Accurate 17-point LUT presets are generated locally and cached under `target/looks/`. It requires the native IPC gateway or the capability-protected local server, rather than a standalone file URL.

`python scripts/verify_ui.py` checks the Rust gateway in explicit mock-capture mode, including 120 cameras and 120 microphones, six rooms, two themes, and four viewport sizes. `python scripts/verify_native.py` checks the release with C922, Shure, Display Capture, independent Preview/Program, real recording, and two loopback-only RTMP destinations. It leaves a screenshot handoff open until `target/phase7-native-close` is created; set `LOGICCUT_NATIVE_AUTOCLOSE=1` for unattended checks. `verify_bridges.py` verifies local OAuth plus a real model turn; `verify_media.py` verifies the active-speaker bridge with generated media. These scripts preserve operator settings and stored destinations. Results and limits are in [PHASE7.md](PHASE7.md).

Tests load `obs.dll` and query its version **without calling startup**. Device capture, module initialization, GPU creation, and real recording are opt-in runtime operations and are not exercised by the test suite. Tests use unique C: system-temp directories for media-path fixtures, sidecars, scripts, captured output, screenshots, and reports. Mock recordings write a genuine sidecar with `backend: "mock"`, and do not fabricate media files.

## Workspace

- `libobs-sys`: generates bindings from this checkout's OBS headers, produces the small CMake configuration header in `OUT_DIR`, discovers installed runtime/module paths, and dynamically resolves the API. Each function pointer is checked at compile time against the generated C signature. `ObsSession` exclusively owns startup/shutdown in this process and keeps the library loaded. Libobs diagnostics are routed to stderr during a session and the previous handler is restored afterward.
- `obs-bridge`: validated scenes, sources, complete transforms, filters, six-track audio, recording configuration/status, markers, sidecar manifests, and OBS scene collection export. `StudioBackend` supports the full in-memory mock and the native adapter. The native adapter configures core, legacy, and DroidCam module paths; initializes audio/video; loads capture/filter/encoder/output modules; and retains output/encoder handles until recording finalization and queued destruction finish. It excludes Qt frontend-only modules, and reports unavailable hardware/plugins as errors.
- `logiccut-mcp`: a library with `McpServer::handle_request(&str) -> Option<String>` and a newline-delimited stdio server. Notifications return `None`. Stdout contains protocol responses; diagnostics go to stderr.

## Run MCP

```powershell
cargo run -p logiccut-mcp
```

The default controller and LogicCut runner are simulations. Set `OBS_DLL_PATH` to override the installed DLL, or use `ObsLibrary::load(path)` explicitly. To create a **separate** native libobs host in the harness process, use:

```powershell
cargo run -p logiccut-mcp -- --real
```

This does not attach to or control a running `obs64.exe`. Cameras and GPU encoders still depend on local device availability and plugin settings. The loader defaults to `C:\Program Files\obs-studio\bin\64bit\obs.dll`; discovered core plugins live in `core/<module>/`, legacy plugins in `obs-plugins/64bit`, and DroidCam in `C:\ProgramData\obs-studio\plugins\droidcam-obs`.

Supported methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`. Tools are:

1. `obs_list_scenes` — `{}`
2. `obs_create_scene` — `{ "name": "Main" }`
3. `obs_add_source` — `{ "scene_id": "scene-1", "name": "DroidCam", "kind": "droid_cam", "settings": {} }`
4. `obs_set_transform` — `{ "item_id": "item-2", "transform": { "pos": [1380,700], "scale": [0.25,0.25], "visible": true, "order": 0 } }`
5. `obs_add_filter` — `{ "source_id": "source-3", "name": "Key", "kind": "chroma_key", "settings": { "key_color_type": "green" } }`
6. `obs_set_audio_tracks` — `{ "source_id": "source-3", "config": { "tracks": [1,2,3,4,5,6], "volume_db": -3, "muted": false, "sync_offset_ms": 80 } }`
7. `obs_start_recording` — `{ "config": { "output_path": "C:/Recordings/take.mkv", "container": "mkv", "encoder": "x264", "audio_tracks": [1,2,3,4,5,6], "fps": 30, "resolution": [1920,1080] } }`
8. `obs_stop_recording` — `{}`
9. `obs_export_scene_collection` — `{}`
10. `logiccut_dispatch` — `{ "command": "intake", "recording": "C:/Recordings/take.mkv", "manifest": "C:/Recordings/take.studio.json", "args": [] }`

`tools/list` supplies the complete schemas, including nested models, defaults, enums, custom OBS IDs (`{"custom":"source_id"}`), and numeric audio/video limits. JSON-RPC parse/request/method/parameter errors use `-32700`, `-32600`, `-32601`, and `-32602`; execution failures use MCP `isError: true`. Tool results include both text and `structuredContent.data`.

An initialization line looks like:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"studio-client","version":"1.0"}}}
```

Recording paths must be absolute normal C: paths; existing media or manifests are never overwritten. Track numbers are 1–6 (bitmask bits 0–5); an empty source track list disables its routing. Recording requires at least one selected track. Container/extension pairs are `hybrid_mp4`/`.mp4` and `mkv`/`.mkv`; encoder choices are `nvenc_h264`, `amf_h264`, and `x264`. Resolution dimensions must be even. Volumes are dB; native sync offsets convert milliseconds to nanoseconds.

## Sidecar and post-production

Stopping writes `<recording_stem>.studio.json` atomically without overwriting. The `StudioManifest` schema is generated from its Rust model and validated by tests. It contains format/OBS/backend versions, the complete recording/video/audio settings, all six track names, scenes/sources/filters/audio routes/transforms, UTC timestamps, monotonic duration, and timeline markers. A failed sidecar write can be retried with `stop_recording`; the backend is stopped only once. `ObsController::add_marker` and `set_track_name` provide direct Rust access without adding tools beyond the specified ten.

`LogicCutRunner` is pluggable. `MockLogicCutRunner` records typed dispatch requests for tests. The process runner needs an explicitly authorized script path; it does not search other checkouts:

```powershell
$env:LOGICCUT_SCRIPT = 'C:\path-to-authorized-cli\lc.py'
$env:LOGICCUT_PYTHON = 'python'
cargo run -p logiccut-mcp -- --process-logiccut
```

The process contract is `python <script> <command> [recording] [--studio-manifest <manifest>] [args...]`, with `intake`, `greenscreen`, `editing_craft`, or `render`. A configured CLI or wrapper must accept that manifest argument. Arguments are passed directly without a shell, stdin is closed, Windows child windows are hidden, captured stdout/stderr is limited to 1 MiB per stream, and nonzero exits/timeouts return errors. Integration tests exercise an isolated temporary Python CLI; the separate existing LogicCut checkout is not accessed.

The HTML prototype runs a separate local simulation of these tools. Its UI clearly labels the preview and actions as simulated. Quick prompts and freeform supported requests update actual preview/deck/audio/recording state and append expandable tool calls. It includes light/dark persistence, both collapsible panels, preview transport, draggable overhead PiP, safe zones, live scopes/meters, marker navigation, mobile layout, and reduced-motion support.
