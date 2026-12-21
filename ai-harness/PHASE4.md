# Phase 4: native camera studio

Launch `target/debug/logiccut-studio.exe`. Windows starts its own libobs session
by default. `LOGICCUT_MOCK_OBS=1` explicitly selects the test backend. A native
startup failure is reported instead of silently switching to a simulated scene.

The 40px custom titlebar supports dragging, double-click maximize/restore, and
native minimize/maximize/close controls. Both drawers and the timeline start
collapsed. The program monitor contains only live OBS video or an honest black
waiting state. Cameras & DroidCam is at the top of the Studio drawer and in
the command palette. The C922 button selects its current enumerated identifier.

DroidCam defaults are imported read-only from `Leaks_and_Logic.json`. Connecting
uses the plugin's real `app_port`, device settings, refresh and connect buttons.
USB mode requires a phone in the plugin's refreshed device list and the installed
phone drivers. A source that has no camera frames stays in the waiting state;
another application can prevent DirectShow from opening a detected webcam.

Wi-Fi availability is checked synchronously at startup and connection changes
with a 250 ms TCP timeout, then at most every two seconds. Native Windows process
snapshots detect `obs64.exe` without starting a subprocess. Health and IPC expose
`droidcam_reachable`, `obs64_running` and `droidcam_busy_by_obs`; a reachable phone
without video while OBS runs shows the exclusive-client explanation. A selected,
activated DroidCam retries activation every three seconds until video arrives,
for both Wi-Fi and USB. An explicit disconnect stops those retries.

Display Capture is also available in Cameras. Its monitor identifier comes from
the installed OBS input's `monitor_id` property list. Windows Graphics Capture
with SDR output supports HDR monitors that reject DXGI duplication. Camera and display selections
reset crop and scale, center the scene item and fit inside the current canvas with
`OBS_BOUNDS_SCALE_INNER`, preserving portrait and landscape aspect ratios.

The loopback-only HTTP server binds an ephemeral port. `/preview.mjpg` serves
multipart JPEG, `/frame.jpg` serves the latest complete JPEG with no-store/CORS
headers (503 until a frame exists), and `/health` reports the native backend, source/camera status,
measured preview FPS, rendered frames and non-black frames. OBS composes at
1920x1080/30; the MJPEG preview is bounded at 1280x720. NV12, I420 and BGRA
conversion respects plane strides. Only the latest JPEG is retained; at most
eight HTTP clients are served. Exit disconnects video callbacks and joins HTTP
workers before releasing sources and shutting down libobs on its owner thread.
The viewport starts with MJPEG and falls back automatically to cache-busted JPEG
polling if native video is non-black but the multipart image has no decoded width.
Polling permits only one outstanding snapshot and stops when the preview closes.
Decoded live frames hide the waiting overlay immediately.

OBS 33's legacy module-loading entry points are no-ops. The host registers all
installed locations and explicitly initializes the discovered packages. Actual
33.x core data can be under `core/<module>/data`; that takes precedence over
empty legacy data directories. Packages requiring OBS's Qt/CEF frontend are
reported as unavailable in this Tauri host. The RTMP catalogue module is deferred
until an explicit stream configuration, because its initializer starts an
internet updater. Plugin configuration is isolated under `target/obs-module-config`.
The host never controls `obs64.exe` or writes the user's scene collection.

## Acceptance

```powershell
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
cargo test --workspace
cargo build --bin logiccut-studio
.\target\debug\logiccut-studio.exe --probe-live
python scripts/verify_ui.py
```

`python scripts/verify_phase4.py` runs those commands serially and additionally
checks the actual Tauri/WebView2 window with `verify_live_desktop.py`. It retains
exit codes, output hashes, camera inventory, geometry and protected-config hash
evidence in `target/phase4/latest-verification.json` and a timestamped acceptance
directory. The desktop check covers native IPC, maximize/restore, titlebar double
click, minimize/close, four window sizes and the maximized monitor/composer. It
accepts either real non-black camera video or the required honest waiting state
when the device is unavailable. The probe requires actual loaded DroidCam and
DirectShow inputs, an enumerated C922, HTTP health, complete MJPEG and snapshot
JPEG responses, and non-black composited Display Capture video. Native desktop
verification also selects Display Capture and exercises the JPEG fallback in
WebView2. The offline verifier reproduces a stalled multipart decoder using local
intercepted fixtures and checks decoded snapshots, polling cleanup and the overlay.

The UI verifier preserves earlier drawer, command, routing, timeline and keyboard
checks, and additionally checks frameless configuration, custom titlebar geometry,
camera actions, absence of simulated viewport art, and zero browser/HTML/network
errors. Offline operation reports no detected cameras and renders no simulated
program video; isolated decoder fixtures are used only by verification.

`LOGICCUT_OBS_LOG=1` enables native diagnostics on stderr for troubleshooting.
Leave it unset for routine use; the probe's structured JSON is written to stdout.

Phase 4.1 acceptance on 2026-12-21: 59 Rust tests passed and all five serial
commands exited 0, including native WebView2 display capture and JPEG fallback.
HTML, browser, HTTP and external-request errors were zero; the protected OBS
collection hash was unchanged. The final TCP sample reported the phone unreachable,
`obs64_running=false`, and `droidcam_busy_by_obs=false` (earlier samples in the same
work session reached the phone). Full exit/hash evidence is retained in
`target/phase4/acceptance-20261221T120116/verification.json`.
