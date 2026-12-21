# Phase 5 implementation and audit

All changes are confined to `ai-harness`. The app initializes its own OBS session; camera defaults are read from the existing OBS collection without writing it. No source changes were made to upstream OBS or separate production projects.

## Preview and resource limits

- Native video callback: 64-point brightness sample and atomic counters while idle; nonblocking `try_lock` staging and zero per-frame allocations while watched. Plane strides and NV12, I420, BGRA, RGBA, YUY2 and UYVY are supported. The exact-half NV12 path uses checked AVX2/SSE4.1 fast paths with scalar fallback; chroma extremes and odd tail widths are compared against scalar output. 1920x1080 is sampled directly at a two-pixel stride into 960x540.
- One latest-frame staging slot, one encoder-owned RGB buffer, one JPEG thread. No frame queue. JPEG quality 80, 4:2:0 subsampling and the encoder library's SIMD path; output capacity is reused. Immutable JPEG publication keeps HTTP writes outside capture/encoder locks.
- Six HTTP connections maximum, TCP_NODELAY, two-second write timeout, condition-variable MJPEG delivery, stale-frame skipping, disconnect detection during camera silence, and joined teardown. Shutdown cancels accepted sockets so partially progressing reads or writes cannot hold a worker open; a dripping unfinished-request regression verifies this path.
- Tauri uses two async workers and at most six blocking workers instead of CPU-count async workers and a default blocking ceiling of 512. The previous HTTP implementation was already capped at eight; that alone cannot explain the reported 251 threads. OBS plugins, codec/GPU drivers and WebView also own threads. Native diagnostics measured about 180 startup threads with eager module loading, versus about 54 after deferring unused FFmpeg/encoder modules. Media/text/encoder/WHIP providers load on explicit feature use and invalidate capability caches. The benchmark records startup and sustained counts; it does not attribute all 251 original threads to HTTP.
- No JPEG work without a viewer or a snapshot request in the last two seconds. Hidden UI detaches video, stops polling/animation work, and resumes on visibility. This avoids encoding when minimized; preallocated buffer capacity remains retained for reuse.

## Reconnect and frontend fixes

DroidCam's live source dimensions protect all phone sources, including hidden sources. Recent video activity gets a six-second grace window. Neither forced TCP refresh nor the timed reconnect path probes a protected stream. Genuine disconnects retry with a 3/6/12/20-second capped backoff, resetting when video resumes. Native activation checks the actual plugin state before clicking its toggle button, preventing repeated activation from deactivating an already active phone. Camera discovery is cached until explicit refresh; hot preview polling no longer builds a complete bootstrap/capability snapshot.

A transient hiccup retains the decoded image and preview URL. The waiting overlay and stalled decoder fallback use a four-second threshold. Scene/audio options and camera buttons retain DOM identity when unchanged. Page teardown removes the stream and native event listener; async polls cannot reschedule after close. No Blob URLs are created by these frontend files.

## Native ownership and feature review

| Area | Contract / correction |
| --- | --- |
| `obs_data_create_from_json` | `Data` releases every created settings object on all exits. |
| `obs_source_get_settings` | Owned reference now released by a guard even if a later argument/symbol conversion fails. |
| `obs_source_properties` | RAII destruction on normal and error exits. Refresh buttons are collected first and properties reacquired after callbacks that can rebuild a list. |
| `obs_source_get_filter_by_name` | New guard fixes the early-error reference leak in filter update. |
| `obs_get_source_by_name` / `obs_scene_from_source` | The first returns a retained source; the latter borrows. Imported scene maps own the retained reference and release through `obs_scene_release`; replacement references are released. |
| Scene creation / source creation | Owned maps release scenes/sources; failed scene insertion releases its source; private discovery sources release after enumeration. |
| Data arrays | Import's retained source array is released after loading. Invalid scene definitions/settings are checked before replacing the native collection. No `obs_data_array_create` call exists in these implementation paths. |
| OBS JSON text | `obs_data_get_json` is borrowed data-owned text. Local `libobs/obs-data.c` explicitly says not to call `bfree` on it. No new string free was added. |
| Outputs / encoders / services | Output guards release encoders and output references; stop waits for asynchronous finalization, preserving handles on timeout; teardown force-stops only this app's outputs. |
| Hotkeys / audio meters | Callback storage lives until unregister/remove; meter teardown detaches and destroys. Fixed idle hotkeys only being processed after IPC arrival. |
| Video settings / recording | Preview disconnects and joins before operations that can replace `video_t`, then reattaches. Other native pixel formats get bounded OBS BGRA conversion instead of silently losing preview. Capture transforms refit when a first nonzero size or changed resolution arrives; fitting a source at 0x0 had left Display Capture black. The native WGC live probe now verifies this fix. Standalone video initialization also supplies the SDR/HDR luminance levels normally supplied by the Qt frontend. |
| Native feature arguments | Missing/wrong required strings now return errors instead of panicking. Import validates/deserializes before clearing the current native scenes. Camera actions reject a missing scene; the frontend can render an empty imported collection. |
| Scenes, transforms, filters, six-track audio, outputs, replay, transitions, studio mode, profiles, imports, AI prompts, frameless controls | Reviewed against the existing typed controller, IPC/browser suites and regression checks. Native output/network publication is not inferred from mock tests. |

Regression tests cover allocation-free active/idle capture, latest-slot overwrite, nonblocking capture under contention, JPEG scratch reuse, all six plane formats, encoder wake/join, HTTP limits and disconnect cleanup, reconnect grace/backoff, FFI early-error cleanup, and malformed native arguments. Browser verification checks retained interaction flows plus transient stalls, four-second overlay, stable controls, hidden disconnect/resume and offline cleanup.

## Reproduction and evidence

Run `python scripts/verify_phase5.py --trim-build-cache` from this directory when C: has limited free space (omit the flag to retain compiler caches). The flag clears only regenerable Cargo cache folders after a successful build, verifies that executable hashes are unchanged, and preserves source and verification evidence. It runs the five requested commands serially with LIBCLANG_PATH set, stores command argv, exit codes, timings and SHA-256 hashes for stdout/stderr, and applies the stronger benchmark thresholds (at least 20 delivered FPS, below 5ms average JPEG encoding, zero dropouts, at least 15 seconds).

Final serial acceptance completed on 2026-12-21. All five commands exited 0; the [receipt](target/phase5-verification/20261221T133508166483Z/receipt.json) contains their exact arguments, output hashes and parsed results. The [source manifest](target/phase5-verification/20261221T133508166483Z/source-sha256.json) was checked again after verification.

| Gate | Final result |
| --- | --- |
| `cargo test --workspace` | 76 passed, 0 failed |
| `cargo build --release --bin logiccut-studio` | Optimized build, 0 errors |
| `logiccut-studio.exe --probe-live` | Passed; live OBS, DroidCam, DirectShow and MJPEG verified; native Display Capture produced nonblack video |
| `logiccut-studio.exe --benchmark-live` | Actual C922, 451 nonblack frames over 15.033 seconds, 30.001 FPS, 0 dropouts, 0 encoder errors, clean shutdown |
| `python scripts/verify_ui.py` | Passed; 0 HTML/browser/external-network errors, 64 layout and 61 occlusion checks |

Final C922 measurements: 4.110 ms average / 4.430 ms p95 JPEG encoding, 0.588 ms average capture callback, 36.274 ms maximum delivered-frame gap, 159.852 MiB working set, 200.949 MiB private memory, 64 threads. Startup took 1.003 seconds with 54 threads. Maximum observed callback time was 1.483 ms; the average is sub-millisecond, but individual scheduler/runtime outliers remain measurable. The [release executable](target/release/logiccut-studio.exe) is 10,653,184 bytes; [artifact evidence](target/phase5-verification/20261221T133508166483Z/release-artifact.json) records SHA-256 `f2129fea83da886034eafc2fcda5bf274d461265e516b03dcd5af57a3c4ffa5d`. Formatting and diff whitespace checks also passed.

The iPhone was unavailable for a physical Wi-Fi/USB endurance test; the reconnect policy is verified with deterministic tests. Process metrics cover the benchmark process, not separate WebView/GPU processes. A passing test suite is functional evidence, not proof that no possible feature bug exists. Earlier unsuccessful verification receipts are retained as development history; the final receipt above is the completed acceptance run.
