# Phase 3

The controller now exposes plugin discovery, DroidCam OBS configuration, lossless collection import, preview/program transitions, streaming, virtual camera, replay buffer, profiles, video/encoder settings, source/item/group/filter/audio operations, hotkeys and diagnostics. All 31 new tools have JSON schemas and matching named Tauri commands.

## Implementation

- `libobs-sys/src/loader.rs` inventories core, legacy, ProgramData, APPDATA and extra plugin directories. `OBS_EXTRA_PLUGIN_PATHS` uses semicolon-separated paths; `discover_with_extra` accepts explicit directories. Descriptors contain the DLL, data directory and origin. Optional runtime functions have ABI-checked signatures and return an explicit unavailable error when an operation needs a missing function.
- `obs-bridge/src/features.rs` is the shared command/schema contract. `feature_controller.rs` validates operations and owns application state; `native_features.rs` implements native calls and output ownership. Mock results are explicitly simulated and never fabricate a recording or saved replay.
- Imports retain the complete original JSON document, including unused sources, global audio devices, groups, filters, transition settings, scene order and unknown fields. The editable model resolves references and nested groups; edits patch the retained document. The installed collection is read only. Export immediately after import compares equal as JSON; the source file's bytes are also checked for changes.
- Stream keys have masked Debug, Display and Serialize implementations. MCP/status responses, mock receipts, IPC tool events and browser tool cards redact them. Repeated occurrences inside an endpoint are also masked. Native logging suppresses message bodies. Credentials remain internal to the native service/output configuration.
- Native outputs own their encoders/services until finalization. SRT uses the OBS custom service and MPEG-TS output; WHIP uses Opus audio. Replay saving waits for the new finalized file. Auto-remux uses the installed OBS remux API, retains the original and refuses an existing destination.
- Installed profiles are discovered and read without writing their files. Profile changes and explicit configuration update only this host's state. Encoder IDs resolve to installed runtime aliases; hardware availability is reported by the native capability catalog.
- Group operations retain child items, support nested groups/scenes and reject nested-scene cycles. Native group transforms are read back after OBS rearranges group coordinates. Audio patches preserve unrelated flags, monitoring fields and nanosecond sync values in imported JSON.
- Native hotkey callbacks queue actions for the existing OBS owner thread. No native handles are sent to Tauri's UI thread.
- `studio-ui/phase3.js` adds six collapsed Studio drawers and Cmd+K actions. The default canvas remains unchanged. The desktop reads the installed inventory; the standalone browser demo labels supported packages and operations as simulations.

## DroidCam contract references

The mapping follows the plugin's [property definitions](https://github.com/dev47apps/droidcam-obs-plugin/blob/master/src/plugin_properties.h), [device/format enums](https://github.com/dev47apps/droidcam-obs-plugin/blob/master/src/source.h), and [source implementation](https://github.com/dev47apps/droidcam-obs-plugin/blob/master/src/source.cc): `app_port`, `resolution_str`, `dev_id_wifi`, numeric device/format values, and the plugin's existing `enable_aduio` spelling. Wi-Fi uses an IP address. USB accepts a serial, `adb:<serial>` or `ios:<serial>`. Updating an existing device invokes its video-property and reconnect callbacks.

## Public surfaces

Use `obs_*` for MCP and the same suffix with `studio_*` for Tauri. Phase 3 Tauri arguments use snake_case and match the MCP schema. Stream and DroidCam configuration use a `config` object; video/encoder/item/audio fields are top-level parameters.

```
list_plugins               list_capabilities          import_scene_collection
configure_droidcam         list_transitions           set_transition
set_studio_mode            set_preview_scene          transition_to_program
configure_stream          start_stream               stop_stream
start_virtual_cam         stop_virtual_cam           configure_replay_buffer
start_replay_buffer       save_replay                stop_replay_buffer
list_profiles             set_profile                configure_video
configure_encoder         update_source_settings     set_scene_item_state
create_group              manage_filter              set_audio_mixer
list_hotkeys              set_hotkey                 trigger_hotkey
get_stats
```

Natural-language requests cover the new requested intents. A structured prompt `{ "name": "obs_...", "input": { ... } }` supports every schema field. Connection requests need real endpoints/credentials; missing details produce an actionable error.

## Verification and limits

Run from `ai-harness`:

```powershell
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
python scripts/verify_phase3.py
```

The verifier serially runs `cargo test --workspace`, `cargo build --bin logiccut-studio`, and `python scripts/verify_ui.py`, recording argv, exit codes, durations and output hashes in `PHASE3-VERIFICATION.json`. It also checks Git scope and that the live collection is unchanged. No additional crates or npm packages were added; the existing workspace target and stripped dependency debug settings remain shared.

Browser verification retains all existing layout/occlusion/actionability checks and adds drawer workflows, secret redaction and layouts at all three required desktop sizes. It waits for actual CSS transitions instead of assuming a wall-clock delay settles them. Artifacts stay beneath `ai-harness/target`, bounded to 128 MiB with an 8 GiB free-space reserve. This replaces the older fixed 40 GiB precondition, which blocked a small browser-only check despite roughly 36 GiB available.

The native capability catalog reports registered types and module failures separately from discovered DLLs. Frontend-only modules and hardware encoders must not be reported as loaded/usable merely because their package was found. Verification inventories the installed OBS 33.0.3 runtime and imports the real collection without initializing capture. It does not broadcast to a service, connect to a physical phone, or operate the user's running OBS process. Native capture remains opt-in through the existing `LOGICCUT_NATIVE_OBS=1` guard, with fallback while obs64.exe is running.
