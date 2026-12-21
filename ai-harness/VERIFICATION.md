# Phase 1 verification

Verified at **2026-12-21 01:56:59 UTC** (December 20 in America/New_York).

| Check | Result |
| --- | --- |
| `cargo test --workspace` | **19 passed, 0 failed**, no ignored tests |
| `libobs-sys` | 3 passed: ABI/constants/layouts, missing-path errors, installed paths/DroidCam, all dynamic symbols and OBS 33.0.3 version |
| `logiccut-mcp` | 7 passed: handshake, ten schemas, complete JSON-RPC workflow, errors, actual stdio binary, fixture process execution, process failures/timeouts |
| `obs-bridge` | 9 passed: all source/filter kinds, transforms, every six-track bitmask, recording/sidecar schema, persistence retry, validation, scene export, stack order |
| `cargo fmt --all -- --check` | Exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | Exit 0, no warnings |
| HTML5 parser | No parse errors |
| Edge/Playwright desktop and 390px mobile | All workflow assertions passed; no JavaScript/browser errors, no horizontal mobile overflow |
| Offline prototype | **0 external requests** |
| `git diff --cached --check` | Exit 0 |
| Upstream OBS | No changes outside `ai-harness/` |

The end-to-end RPC test creates a scene; adds DroidCam, DisplayCapture, and Browser; changes the transform; adds ChromaKey and LUT filters; routes all six audio tracks; starts/stops recording; validates the actual generated sidecar against the manifest schema; exports the collection; and dispatches recording + manifest to the mock LogicCut runner. The process runner is separately tested against temporary Python CLI fixtures, including all four commands, literal shell metacharacters/spaces, output capture, nonzero exit, and timeout.

Browser verification covers every scene, green-screen building, hiding/showing sources, DroidCam PiP, routing, safe zones, scopes, preview transport, live recording timer, marker creation/navigation, stop/dispatch, expandable tool JSON, both panel toggles, persisted themes, freeform prompt submission, mobile layout, and reduced motion. Dark, light, and mobile screenshots were rendered and inspected.

## Durable local evidence

Serial command receipts, exit codes, SHA-256 output hashes, logs, and the combined boundary audit are in:

`C:\Users\bcw19\AppData\Local\Temp\logiccut-phase1-verification-it5z6vle\verification.json`

Individual receipts are `format.receipt.json`, `clippy.receipt.json`, `workspace-tests.receipt.json`, and `studio-ui.receipt.json` beside that file. All four completed with exit 0, and each captured output hash was revalidated serially. Browser report and screenshots are in:

`C:\Users\bcw19\AppData\Local\Temp\logiccut-phase1-ui-teum4ngp\`

Cargo build/test artifacts are also in system temp, under `logiccut-phase1-verification-tvvyrnnc\target`. The earlier workspace-local target directory was relocated there; `ai-harness/target` does not remain. To rerun while reusing that cache:

```powershell
python scripts/verify_phase1.py --cargo-target-dir 'C:/Users/bcw19/AppData/Local/Temp/logiccut-phase1-verification-tvvyrnnc/target'
```

The shared-local-kit guide, help, and resource snapshot were read successfully. Its advisory reservation and requested job runner failed before launch because its existing root configuration references a missing unrelated septic directory. The toolkit configuration and reservations were left untouched. `scripts/verify_phase1.py` supplied explicit local job receipts instead.

Upstream OBS ignores arbitrary new root directories with `/*`. Only the harness files were force-added to Git so they are visible as staged additions; the upstream ignore rules were not modified. No commit was created.

## Runtime verification boundary

Installed DLL loading, symbol resolution, and version queries were exercised read-only. Tests did **not** call `obs_startup`, initialize devices or GPU capture, or create real media. The native implementation is opt-in with `--real`; its hardware/plugin-dependent recording path was not exercised. Sidecar/workflow tests use the full mock backend and label the manifest accordingly. Process tests use only temporary CLI fixtures. The separate existing LogicCut checkout, D:, the RVM directory, and running `obs64.exe` processes were not accessed or changed.
