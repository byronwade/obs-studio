# Phase 2: native desktop app

The new `crates/studio-app` crate embeds `studio-ui/prototype.html` directly. No Node toolchain, web build step, external font, or frontend dependency is required. Tauri configuration follows its [frontendDist documentation](https://v2.tauri.app/reference/config/).

Build and verify from `ai-harness`:

```powershell
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
cargo test --workspace
cargo build --bin logiccut-studio
python scripts/verify_ui.py
python scripts/verify_bridge.py
python scripts/verify_desktop.py
```

Run `target\debug\logiccut-studio.exe`. By default it uses an explicitly labelled mock OBS backend. It loads `obs.dll` read-only to report its actual version and checks installed core modules and DroidCam. Mock recordings write genuine sidecar manifests but do not fabricate media files.

To opt into capture, set `LOGICCUT_NATIVE_OBS=1`. The app requires OBS 33.0.3, installed core modules, and a successful process inventory with no `obs64.exe`. `LOGICCUT_HEADLESS=1` always forces fallback. Native initialization or source setup failures fall back with the exact reason in bootstrap and the runtime badge. No existing OBS process is controlled. Physical capture and encoders require suitable source settings and hardware.

Set `LOGICCUT_SCRIPT` to an explicitly authorized absolute path to `lc.py`, and optionally `LOGICCUT_PYTHON`. Unconfigured runners report an actionable error; they never claim a successful handoff. The protected production LogicCut and RVM directories and non-C: scripts are excluded by this Phase 2 adapter. RVM is an external post-production operation, not a seeded native filter.

LogicCut dispatch runs on a background thread. Its queued receipt and completion/error are exposed through bootstrap/preview `handoffs`. Tests can inject any `LogicCutRunner` and run synchronously. Exact argv contract: `python lc.py <command> [recording] [--studio-manifest manifest] [args...]`; commands are intake, greenscreen, editing_craft, render. No shell is used.

All 14 `studio_*` invokes are public Tauri handlers and plain `StudioState` methods. A dedicated owner thread holds the controller/MCP/native session; shared state contains only a synchronized channel. Native handles never receive an unsafe `Send` implementation. `studio-tool` events stream running and complete/failed tool cards with unique IDs and exact input/output. Scene switches and filter updates extend the original MCP registry with `obs_select_scene` and `obs_update_filter`.

Preview provides current scene layers, transforms, visibility, recording timer and job status. The canvas renders that structured scene state; it is not a raw libobs framebuffer. Native audio levels use OBS volume-meter callbacks and report the maximum measured source peak routed to each track, respecting mute. Samples expire after 750 ms. Tracks without fresh samples (including mock mode) report `available:false`; the UI shows unavailable meters rather than inventing activity. File/browser mode retains the original animated simulation and offline behavior.

`--ipc-test` is a headless newline-delimited JSON adapter for independent tests. It uses the same `StudioState` methods with a mock runner and never opens capture devices. `scripts/verify_bridge.py` connects Playwright's browser bridge to this real Rust adapter, exercising prompts, scenes, visibility, filters, tracks, recording, sidecars, failures and empty scenes.

Dependencies use the shared `target` directory, no debug symbols, and no incremental builds. Cargo selects versions compatible with installed Rust (currently 1.91.1) through `.cargo/config.toml`; the lockfile records the selected Tauri v2 packages.

The independent desktop verifier launches only its own hidden Tauri child, forces mock capture, connects to its temporary local WebView2 debug endpoint, checks registered invokes and streamed events, verifies target window sizes, then closes its own window. It does not attach to an existing browser or OBS process.

Seeded background sources are at the bottom of the actual OBS stack; `studio_index` preserves the approved source-list display order independently. Scene and source names remain globally unique while `studio_label` preserves the UI labels.
