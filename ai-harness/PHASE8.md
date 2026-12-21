# LogicCut Studio Phase 8

Verified on Byron-Home, 2026-12-21T19:14:35.491505+00:00. Branch `feat/ai-harness-33.0.3`; Phase 7 source baseline `684f499`. Final release SHA-256: `a425fee73e1e36b3f7421a9f21d4dbef23571cb000a13d8fa39ae21b917bddac`.

## Result and measurements

| Metric | Phase 7 recorded | Phase 7 rerun before edits | Phase 8 final |
| --- | ---: | ---: | ---: |
| Release binary bytes | 10,021,376 | 10,021,376 | 10,138,112 |
| HTTP ready, ms | 1,445.637 | 1866.259 | 1569.385 |
| First contentful paint, ms | 428 | 692 | 452 |
| Backend WorkingSet64, MiB | 167.352 | 166.500 | 150.492 |
| Preview FPS | 29.997 | 30.003 | 29.995 |
| Callback + JPEG stage, ms | 2.012 | 3.031 | 4.159 |
| JPEG mean, ms | 1.625 | 2.287 | 1.602 |
| JPEG p95, ms | — | 3.019 | 1.868 |
| Encode errors | 0 | 0 | 0 |
| Same read-only subscription prompt, ms | 18,906 | — | 7063.0 |

The final backend working set is **16.860 MiB / 10.07% below Phase 7's recorded figure**, and 16.008 MiB below the fresh before-edit rerun. The preview remains the same bounded monitor resolution; recording/export resolution stays independent of the monitor canvas.

Both before and after measurements launch a fresh `logiccut-studio.exe --serve-ui --phase6-live`, select the same C922/Shure setup, navigate with headless Microsoft Edge, read `PerformancePaintTiming`, wait four seconds, and sample backend `WorkingSet64`. Separate browser/WebView processes are excluded, exactly as in Phase 7. These are single fresh-process samples under ordinary desktop load, without flushing OS caches. The callback-plus-JPEG metric excludes camera exposure, USB, GPU rendering/readback and display latency. The benchmark now also requires actual JPEG encodes, preventing a disconnected monitor from producing an artificially low RAM sample.

The separate delivered-frame benchmark passed with the full report in `target/phase8-verification.json`. Its raw process output is recorded in the external `final-frame-benchmark.log` receipt. No working-set eviction API is used.

## Implementation

- LogicCut installation health checks `.runtime/Scripts/python.exe` first, then `.venv`, `lc.py`, and module readiness. It does not require Git. Real processing verifies readiness beyond the cached installation probe. `repo_health` is `ready`.
- Both monitors use small, private OBS canvases. The real Program source, including the native transition object, is scaled inside the private canvas before GPU readback. Original scenes, transforms and the recording canvas retain their full resolution. This removes full-resolution CPU readback from the monitor-only path. JPEG buffers reserve a bounded compressed-frame budget rather than uncompressed frame capacity.
- An available C922 is selected directly while the phone is offline; an online phone retains startup priority. DroidCam's runtime is loaded on explicit selection/refresh. The native verifier proves that deferred loading still works. Device refresh now honors its argument.
- Startup captures allocator allocated/committed/reserved totals and requests bounded optimization of unused Windows LFH caches. This is not attributed as the principal memory saving. A segment-heap experiment increased RAM and was rejected; it is not enabled in the delivered executable.
- HTTP chat uses `/api/chat/stream` SSE, and the native UI receives the same `studio-ai` events. Events distinguish request acceptance, model start, actual provider output arrival, and running/completed tool calls. Model deltas expose character counts rather than unfinished structured arguments. Tool cards and prose use safe DOM text rendering.
- The planner uses Codex app-server stdio with an ephemeral, read-only thread, disabled runtime shell/search tools, compact schemas and a short Studio-specific instruction. Requests are bounded to eight Studio calls. Proposal review remains an explicit operator step. Proposal data locks are released before waiting for the provider.
- Scene selection accepts either a scene name or an identifier. Busy prompt submission gives feedback. Authenticated monitor URLs survive refresh and snapshot cache-busting. The six-room shortcut, popover, review/dismiss/apply, source/mixer, color, audio and delivery passes all run against the shared gateway.
- Collection import releases preview-held scene references and drains removed sources before native loading. The native regression reselects and verifies the restored camera after importing the original collection, catching stale native item handles.

## Security audit and regression proof

Control and camera HTTP listeners bind only `127.0.0.1`. The Codex integration uses stdio, not an exposed WebSocket listener. Native commands pass through the same path validation and response redaction policy.

| Finding | Delivered policy |
| --- | --- |
| Prefix Host matching / no Origin validation | Exact numeric loopback Host and actual port; reject duplicate headers; strict same-origin control requests and explicit trusted native/control origins for camera images |
| Missing/wrong token returned 403 | Constant-time capability comparison; 401 for missing/wrong credentials; separate per-process camera capability |
| Oversized body closed without status | 64 KiB control limit, no camera request bodies, 413 response; malformed/ambiguous requests rejected; bounded draining preserves rejection statuses on Winsock |
| Unbounded or arbitrary paths | Normal absolute local media/LUT inputs; reject traversal, UNC/device paths, ADS, wrong extensions and misleading links; generated outputs confined to Studio target with canonical ancestor checks; collection imports accept objects rather than arbitrary file reads |
| Secrets could cross diagnostics | OAuth/access/refresh/identity/client-secret fields included in recursive redaction; raw child stderr discarded; full libobs formatted-log escape hatch removed; stream keys remain DPAPI-protected |
| UI script injection / missing HTTP CSP | External scripts only, strict HTTP/Tauri CSP, no `unsafe-eval`, no untrusted `innerHTML`; literal malicious scene names and tool results tested in Edge |
| Resource exhaustion | Four control workers, six camera clients, one AI turn, two media jobs, fixed header/body/process-output budgets and deadlines; bounded event/DOM/history stores |

`verify_security.py` passed 44 assertions, including:

- Missing or wrong capability returns 401: ''.
- Missing or wrong capability returns 401: 'wrong-capability'.
- External Origin rejected with 403.
- Exact Host validation: evil.example.
- Exact Host validation: 127.0.0.1:52732.evil.example.
- Exact Host validation: 127.0.0.1:52733.
- Unsafe media path rejected: auth.json.
- Unsafe media path rejected: UNC.
- Unsafe media path rejected: UNC.
- Unsafe media path rejected: auth.json.
- Oversized body returns 413.
- Invalid JSON returns 400.
- Serialized collection text cannot bypass recursive path validation.
- Duplicate Host rejected.
- Strict CSP header on UI.
- API masks stored stream keys.
- DPAPI vault contains no plaintext stream key.
- Isolated account state: signed_out.
- Isolated account state: corrupt.
- Isolated account state: invalid_token.
- Isolated account state: expired.
- Native login generates S256 PKCE challenge.
- Native login generates random CSRF state.
- OAuth callback binds numeric loopback.
- OAuth callback rejects state mismatch.
- State mismatch causes no exchange or persistence.
- Real native code exchange verifies PKCE and persists isolated auth.
- New isolated login displays connected.
- Expired fixture refreshes through loopback token endpoint.
- Refreshed credentials persisted only in fixture home.
- Native account plan and model catalog reported.
- Studio logout removes only its isolated account.
- Scene XSS is rendered as text without execution.
- Untrusted tool results render as text in AI cards.
- Untrusted UI rendering uses DOM and textContent.
- Runtime logs contain no test stream key.
- Runtime logs contain no OAuth fixture token.
- Camera endpoint rejects missing capability.
- Camera endpoint rejects bad capability.
- Camera endpoint rejects external Origin.
- Camera endpoint rejects invalid Host.
- Camera endpoint rejects request bodies.
- Authenticated camera snapshot succeeds.
- Shared real auth.json bytes unchanged.

The upstream OAuth callback is a separate protocol boundary: it uses a numeric loopback listener plus PKCE and random state, rather than Studio's UI capability. Its actual state mismatch and code exchange are exercised against the installed native runtime and a loopback mock issuer.

## ChatGPT login and subscription

Studio-owned Codex credentials live in a user-restricted Windows directory. The shared `%USERPROFILE%/.codex/auth.json` is read only for initial import and is never a login/logout/refresh destination. Overrides that alias the shared home/auth path are rejected. OAuth persistence and refresh remain owned by the installed Codex runtime. Negative tests use temporary homes under the external Phase 8 folder and loopback issuer/refresh/revoke services.

Automated results: missing credentials, corrupt JSON, invalid access token, expired access, S256 challenge generation, unpredictable state, wrong-state rejection without exchange/persistence, matching-verifier token exchange, isolated persistence, expired-token refresh and isolated Studio logout all passed. Codex's authorization-code flow uses state and PKCE; it does not emit a separate OIDC nonce parameter, so no nonexistent nonce check is claimed.

The real account reports **promax**, with 6 available models: `gpt-6.1-terra`, `gpt-6.1-sol`, `gpt-6-astra`, `gpt-6-sol`, `gpt-6-luna`, `gpt-5.6-luna`. `account/read` and `model/list` supply the verified badge and picker. The native verifier checks both and performs a real read-only ChatGPT turn with provider and tool-progress events. All shared-auth byte-hash checks passed.

## Live AI action verification

All 8 turns used the real `ChatGPT subscription` engine through this executable's chat endpoint. Before/after checks use native libobs Program/audio/filter getters, independent of the proposal cards. Exact prompts, ordered calls, argument/result cards, every streaming event, timings and before/after state are in `target/phase8-ai-verification.json`.

| Turn | Executed tools | First progress, ms | Provider TTFT, ms | Total, ms | State result |
| --- | --- | ---: | ---: | ---: | --- |
| 1 | obs_create_scene, obs_select_scene | 16.1 | 5467.7 | 6640.5 | Verified |
| 2 | obs_set_audio_mixer | 10.3 | 8928.0 | 10374.6 | Verified |
| 3 | obs_set_audio_mixer | 11.1 | 6117.7 | 7298.0 | Verified |
| 4 | obs_set_studio_mode, obs_set_preview_scene, obs_set_transition, obs_transition_to_program | 9.2 | 5904.2 | 7604.7 | Verified |
| 5 | obs_set_preview_scene, obs_set_transition, obs_transition_to_program | 9.8 | 4756.2 | 6407.9 | Verified |
| 6 | studio_grade | 9.5 | 4735.0 | 6285.0 | Verified |
| 7 | studio_propose_edit | 24.7 | 5200.6 | 6735.7 | Verified |
| 8 | studio_apply_edit | 15.1 | 6242.8 | 7419.4 | Verified |

Median first progress: **10.7 ms**. Median actual provider output arrival: **5685.9 ms**. Median complete turn: **7016.8 ms**. Acceptance/progress timing is not represented as provider TTFT. Different mutation prompts are not a controlled comparison with Phase 7's single read-only turn; the bridge verifier retains that same read-only prompt separately.

The test creates and switches a scene, mutes/changes Shure gain/unmutes, takes Preview through Cut and Fade, applies an actual native LUT, proposes an edit, explicitly reviews it as the test operator, and asks AI to apply it through the real LogicCut worker. The source recording hash remains unchanged. Original scene names, microphone gain/mute and camera operation are restored; test scenes/filters are removed by restoring the original in-memory collection. No public stream is started.

## Acceptance and desktop captures

| Required check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | Passed, zero diffs |
| `cargo clippy --workspace --all-targets -- -D warnings` | Passed, zero warnings |
| `cargo test --workspace` | 101 passed, zero failed |
| `cargo build --release --bin logiccut-studio` | Passed with LLVM/libclang configured |
| `verify_ui.py` | 148 checks; 96 layout audits; no JS/console/network errors |
| `verify_native.py` | 45 checks; real camera/microphone, native recording, two loopback-only RTMP outputs, native account/model/AI progress and restoration |
| `verify_media.py` | Real LogicCut silence trim, active-speaker assembly, CrispVoice/loudness and export presets; originals preserved |
| `verify_bridges.py` | Runtime ready, safe subscription/model probe, same-prompt live AI turn |
| `verify_security.py` | 44 endpoint/auth/redaction/XSS/CSP assertions |
| `verify_ai_live.py` | 8 live turns, native state checks and complete restoration |
| Delivered-frame benchmark | Passed, zero dropouts and encode errors |
| Final process inventory | Zero stray Studio/test Studio processes |

These are fresh, unmodified full-desktop PNGs from the final release executable, with real camera content in both Preview and Program, not the solid color test scene. They were visually inspected; no crop, resizing, compositing or pixel edits were applied.

- `C:\Users\bcw19\agent-tools\logiccut-phase8-main.png` — 7680×1440, 2,059,463 bytes, SHA-256 `df414dbc09fbbd53880b2f2907a389af59f978687fde9bc23de40153051af1c2`.
- `C:\Users\bcw19\agent-tools\logiccut-phase8-live.png` — 7680×1440, 2,182,533 bytes, SHA-256 `38fb06bb0447d262e78f3d6bac87adbc443c99404247c92ca1ec7faa4625e8db`.

## Evidence, isolation and references

Canonical summary: `target/phase8-verification.json`. Before/after metrics: `target/phase8-baseline.json`, `target/phase8-after.json`. Final UI: `C:/Users/bcw19/Documents/Codex/logiccut-obs-studio/ai-harness/target/phase8-ui/20261221T190829Z/verification.json`. Native/media/bridge/security/action records are under ignored `target/phase8-*` paths. External command receipts/logs, mock services, runtime caches and temporary profiles are under `C:/Users/bcw19/agent-tools/phase8-20261221`. Each final receipt records argv, exit code, elapsed time, output size and SHA-256. All executable-based reports above match the final release hash.

The protected LogicCut installation and its scratch directory remain integration inputs. Imports use bytecode-disabled Python; processing cache/intermediate paths are redirected to the external folder, and review outputs are new UUID jobs. No original OBS collection file or real shared auth file is written. Verifiers restore their destination/settings snapshots and stop their owned processes.

The shared local toolkit README was read and its resource snapshot used. Reservation failed on its existing unrelated missing-root configuration, which was not changed; the external hidden-process runner supplied explicit receipts instead. Generated Python bytecode was moved to an external quarantine.

Final integrity verification scanned 91 output files for the actual shared and Studio-owned credential values, found zero credential leaks, confirmed the shared authentication file's original byte hash, and found zero Studio/test Studio processes.

Protocol and platform references: [Codex app-server](https://learn.chatgpt.com/docs/app-server), [upstream OAuth callback](https://github.com/openai/codex/blob/main/codex-rs/login/src/server.rs), [Windows heap resource optimization](https://learn.microsoft.com/en-us/windows/win32/api/heapapi/nf-heapapi-heapsetinformation). OBS APIs and scene/view ownership were checked against this checkout's `libobs/obs.h` and native implementation.
