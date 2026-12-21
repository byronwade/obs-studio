# LogicCut Studio Phase 7

Accepted on Byron-Home, 2026-12-21T17:37:10.643541+00:00. Branch `feat/ai-harness-33.0.3`; Phase 6 baseline commit `8a00398`.

Implementation commit: `recorded in the following report revision`.

## Result

The native studio has six rooms: Inputs, Edit, Live, Color, Audio and Deliver. A single frameless bar contains room navigation, the selected-object Ask/Command field, Agent Activity, theme and native window controls. Both drawers consume layout columns. Settings, room/theme choice and keyboard bindings persist through Rust. Local Inter/Geist Mono and inline SVGs work without a CDN.

Inputs keeps real camera/display/DroidCam controls, per-source visibility/lock/solo, measured Shure WASAPI levels and virtualized lists. Edit reviews or dismisses a processing proposal before Apply queues a new output; returned edit segments populate the timeline. Live has independent OBS Preview/Program, Cut/Fade, real recording/replay and DPAPI-backed multi-RTMP outputs. Color uses actual native primaries and generated 17-point LUTs, with a captured Before image and live After wipe. Audio provides measured peak history, real A/B speech repair, six-track routing and CrispVoice with two-pass loudness mastering. Deliver lists recordings and queued jobs, renders Master/Shorts/clip presets, and exposes the destination vault and stream controls.

Context menus and monitor region prompts attach selected-object metadata and normalized region coordinates to AI turns. Tool cards/logs and source/microphone lists are bounded. Fuzzy commands and AI prompt submission share the Ask field. `1`–`6`, Ctrl/Meta+K, `[`, `]`, `T` and `?` are supported alongside the retained configurable output shortcuts.

## Before / after

| Metric | Phase 6 | Phase 7 |
| --- | ---: | ---: |
| Release binary bytes | 11,321,856 | 10,021,376 |
| HTTP ready ms | 2,530.96 | 1,445.637 |
| UI first contentful paint ms | 712 | 428 |
| Preview FPS | 30.008 | 29.997 |
| Callback + JPEG stage ms | 5.033 | 2.012 |
| JPEG mean ms | 4.564 | 1.625 |
| WorkingSet64 MiB | 167.051 | 167.352 |
| Crates | 4 | 4 |
| Source files | 58 | 54 |
| Physical text lines | 17,081 | 16,559 |
| Clippy warning emissions | 38 | 0 |
| Dead-code warning emissions | 0 | 0 |

Binary reduction: **11.49%**. Final executable SHA-256: `9c0685fb7d194469c05e54480e12234e347eb28fa5a3e25332eb753cfc960c6f`.

Measurements use the same fresh native `--serve-ui --phase6-live` process, C922/Shure setup, local HTTP interface and headless Microsoft Edge PerformancePaintTiming method. RAM is the backend process WorkingSet64, excluding the separate browser's child processes. Pipeline stage time sums measured callback and JPEG encoding durations; it excludes camera exposure/USB and display latency. These are single fresh-process samples under normal desktop load, without flushing OS caches. Counts cover files under `crates/` and `studio-ui/`, excluding generated schemas; binary files count as files and contribute zero text lines. Baseline and final manifests include per-file hashes.

The release profile uses opt-level 3, full LTO, one codegen unit, stripped symbols and abort-on-panic. Removed embedded legacy assets and per-command wrappers reduce the executable. The retained gateway/headless/MCP interfaces still expose the native capabilities. Filter search caches normalized channel text in Rust and scans once; metering updates visible rows. HTTP buffers and header checks avoid repeated small allocations. Windows preview now uses the system WIC JPEG codec at quality 0.8 with explicit 4:2:0 sampling. The cached thread-local COM factory receives BGR directly from the SIMD converter, avoiding an additional frame-sized copy and color swizzle. RGB callers retain a reusable conversion buffer; non-Windows builds retain the Rust JPEG fallback. A decode regression checks channel order and caller-buffer reuse. The existing bounded latest-frame pipeline remains intact.

The additional 15-second delivered-frame benchmark passed: **451 frames / 29.999 FPS**, 1.591 ms mean / 1.808 ms p95 JPEG, 0 dropouts and 0 encode errors. RAM in that run was 161.02 MiB. The earlier Rust JPEG candidate exceeded the existing 5 ms encoder gate (5.811 ms), which prompted the WIC change; its failed receipt remains in target for traceability.

## Cleanup

- **16 obsolete files / 2,770 physical lines removed**, with old versions recoverable from `8a00398`.
- Three active Phase 6 verifiers renamed and updated; counting those old paths as deletions gives 19 paths / 3,147 lines. They are not counted as obsolete files above.
- **65 Rust declarations removed**, including obsolete Tauri wrappers/modules and eight unused FFI entries.
- **101 named JavaScript function declarations removed** from the prior assets, counting duplicate backup copies.
- **418 unused backup CSS rules removed**; 196 further rules belonged to the replaced stylesheet, 614 legacy rules total.
- **3 unused dependency declarations removed**: studio-app `thiserror`/`tracing`, logiccut-mcp `thiserror`. The Windows codec adds a libobs-sys declaration of the already shared windows 0.62.2 crate; jpeg-encoder is now restricted to non-Windows builds. No feature flag removal was necessary. No blanket dead-code allowance was added.

Counts use declaration-name multiset differences across Rust/JS/HTML and parsed CSS qualified rules, including nested media rules. The complete lists and hashes are in `target/phase7-cleanup.json`. Active verification entry points are `verify_ui.py`, `verify_native.py`, `verify_bridges.py`, `verify_media.py` and `benchmark.py`; `phase3-cases.json` remains because Rust regression tests include it.

## Acceptance

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed |
| `cargo clippy --workspace --all-targets` | 0 warnings, 0 dead-code warnings |
| `cargo test --workspace` | **97 passed**, 0 failed, 16 suite/doc-test summaries |
| `cargo build --release --bin logiccut-studio` | Passed with LLVM/libclang configured |
| Browser | **148/148 checks**, **96 layout audits**, 0 HTML/JS/console/network errors |
| Scale | 120 camera + 120 microphone fixtures; bounded DOM; 31.00 ms filter; 3538 byte serialized window; mute/solo/six-track routing passed |
| Contrast | Dark primary/muted 16.29:1 / 8.01:1; light 15.98:1 / 6.22:1; visible text >=12 px |
| Native release | **35/35 checks**, exact embedded JS/CSS verified, no browser/request errors, clean exit 0 |
| C922 / Shure | Real non-black C922; 29.995 measured FPS; exact `Microphone (2- Shure MV7+)` with 20 measured samples |
| Native video / audio controls | Native minimize/maximize/close, visibility/lock/solo restoration, independent Preview/Program JPEGs, Display Capture, Cut/Fade, Before capture, actual LUT pixels and A/B speech repair passed |
| Dual-monitor delivery | Preview 29.836 FPS / Program 30.318 FPS measured from fresh JPEG encode counters together |
| LUT pixel test | Fixed native blue frame `[33, 75, 175]` to warm-graded `[35, 73, 156]`; output pixels changed through OBS, not CSS |
| Recording | 5,486,166 bytes, 3.633 seconds, 1 video / 6 audio streams; decoded mic PCM peak 5 |
| Multi-RTMP | Two simultaneous loopback-only receivers, positive transferred bytes and measured bitrate; no public broadcast |
| OAuth / live AI | Connected/Ready; actual `gpt-6.1-sol` subscription turn completed `obs_list_scenes`; 18906.00 ms; no raw credentials returned |
| Media gateway | Real queued silence-trim, active-speaker assembly, CrispVoice/loudness and three export presets passed against this executable |
| Loudness | -16.13 LUFS, -2.00 dBTP, 2.30 LU LRA on the completed master |
| Shutdown / storage | **0 stray logiccut-studio.exe processes**; C: free 523,226,128,384 bytes / 487.29 GiB |

The account reader uses access/refresh availability rather than ID-token expiry as an authorization signal. Tests cover expired identity claims, refreshable expired access, unavailable/empty/malformed/signed-out credentials and safe fields. Codex continues to own refresh and model entitlement checks.

Acceptance caught and corrected two issues: the Preview viewer now detaches before disabling its HTTP view, and LUT presets use enough samples to avoid shadow lift after OBS's linear-light conversion. The real recording clock uses the take's timestamps. AI/native collection mutations refresh the scene registry.

Cancelled IPC requests during a deliberate reload/window close are retained separately as cancellation diagnostics; genuine request failures fail acceptance.

## Native desktop captures

These are true PNGs of the entire 7680x1440 virtual desktop. They were captured from the running native executable, checked for nonempty/nonblack pixels, and visually inspected. No crop, resize, compositing or pixel edits were applied.

- `C:\Users\bcw19\agent-tools\logiccut-phase7-main.png` — 2,167,384 bytes; SHA-256 `f0d3f8ffdfb22c873fbd9f46e307680caec6aaebd9e583fd785109814eb3714a`.
- `C:\Users\bcw19\agent-tools\logiccut-phase7-live.png` — 1,630,699 bytes; SHA-256 `8355f376555f10477c26a07712e5242c43be492957e7424f80dee1e94a240949`.

## Evidence and scope

Canonical record: `target/phase7-verification.json`; baseline: `target/phase7-baseline.json`; raw after sample: `target/phase7-after.json`. Browser evidence: `C:\Users\bcw19\Documents\Codex\logiccut-obs-studio\ai-harness\target\phase7-ui\20261221T173331Z\verification.json`. Native, subscription and processing records: `target/phase7-native/verification.json`, `target/phase7-bridges.json`, `target/phase7-media.json`. Serial command receipts include argv, exit codes, durations, byte counts and verified output hashes. All accepted executable-based reports reference the final SHA-256 above. Generated reports, media, caches and binaries stay under ignored `target/`.

The 120+120 test uses explicitly labelled synthetic channels and is rejected on the native backend. The active-speaker test uses generated camera files and alternating speech-based mic tracks, with original hashes unchanged. C922, Shure, native recording, Display Capture and both RTMP receivers use real hardware/native outputs. DroidCam is loaded and its source exists; the phone was accurately reported unreachable. A/B live repair is OBS RNNoise, while CrispVoice and LUFS mastering process files. Before color comparison is explicitly a captured frame; After is live. Exposure/lift maps to OBS brightness, and temperature/tint map to real channel gains. Region prompts carry structured selection coordinates and metadata.

The supplied reference was read completely; its file itself ended with a truncated-tail marker. Styling follows that six-room layout and the local, readable workbench direction at [design.thorbis.com](https://design.thorbis.com/).

The shared toolkit README, help, memory/process snapshots were read. Reservation and job launch failed on its pre-existing unrelated missing-root configuration; that configuration was unchanged. Local hidden-process receipt writers supplied the serial verification evidence instead. Automatic review blocked recursive deletion of generated Python bytecode; the cache was preserved through a checked, reversible move to ignored target/phase7-bytecode-quarantine instead. No protected LogicCut source, scratch directory, or rvm installation was modified. Existing LogicCut code is invoked read-only for the requested bridge tests, with bytecode disabled and all new processing outputs/cache rooted in this harness.
