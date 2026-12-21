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

The loopback-only HTTP server binds an ephemeral port. `/preview.mjpg` serves
multipart JPEG, and `/health` reports the native backend, source/camera status,
measured preview FPS, rendered frames and non-black frames. OBS composes at
1920x1080/30; the MJPEG preview is bounded at 1280x720. NV12, I420 and BGRA
conversion respects plane strides. Only the latest JPEG is retained; at most
eight HTTP clients are served. Exit disconnects video callbacks and joins HTTP
workers before releasing sources and shutting down libobs on its owner thread.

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
DirectShow inputs, an enumerated C922, HTTP health, and a complete JPEG response.

The UI verifier preserves earlier drawer, command, routing, timeline and keyboard
checks, and additionally checks frameless configuration, custom titlebar geometry,
camera actions, absence of simulated viewport art, and zero browser/HTML/network
errors. Browser simulations remain explicitly offline and never invent detected
cameras or feed imagery.

`LOGICCUT_OBS_LOG=1` enables native diagnostics on stderr for troubleshooting.
Leave it unset for routine use; the probe's structured JSON is written to stdout.
