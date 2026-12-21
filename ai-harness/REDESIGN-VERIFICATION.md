# Zen studio redesign verification

All ten acceptance criteria pass. Verified 2026-12-21 02:21 UTC (December 20 in America/New_York), on `feat/ai-harness-33.0.3`.

Open [the standalone prototype](studio-ui/prototype.html). Append `?demo=panels`, `?demo=cmdk`, or `?demo=light` for the demo states. All studio/tool/recording actions are local simulations; no native OBS session is controlled.

| Acceptance criterion | Evidence | Result |
| --- | --- | --- |
| 1. Valid HTML, no console errors, zero HTTP/HTTPS/WS | html5lib: 0 errors; Edge: 0 errors; requests: 0 | Pass |
| 2. No scrolling at 1440x900, 1280x800, 1920x1080 | Each size tested in four demos and eight panel combinations; both root and body bounds checked | Pass |
| 3. Zen defaults; composer entirely below canvas and inside viewport | Canvas bottom 737.25px; composer top 829.75px, bottom 878.75px; all panels and palette closed | Pass |
| 4. Chips and prompts mutate state and stream tool calls | All five chips, freeform prompts, running indicator, conversation, completed calls, JSON, timings, rapid action queue | Pass |
| 5. Command palette keyboard interaction | Ctrl+K and Cmd+K; query filtering; arrows/wrap; Enter; Esc; empty query results; focus trap/return | Pass |
| 6. Drawer, inspector tabs, timeline | Four scenes, all source types, visibility, filters, live audio/routing, drag/nudge, seven color controls, WB/LUT, pixel scopes, QC; eight timeline lanes, overlays, markers, recording | Pass |
| 7. Demo URL states | Panels, palette with scene query, light zen; verified at every required size | Pass |
| 8. Updated scripts/verify_ui.py | Edge channel msedge; 37 layouts including mobile; screenshot generation; full workflow exit 0 | Pass |
| 9. Rust workspace regression | cargo test --workspace: 19 passed, 0 failed; LIBCLANG_PATH=C:\Program Files\LLVM\bin | Pass |
| 10. Screenshot inspection | 1440x900 zen, panels, palette inspected; light, color, QC, mobile also reviewed | Pass |

`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `git diff --check` also pass. Rust crates were not changed.

The default uses a 40px title bar, centered 16:9 canvas, quiet floating transport, and always-visible glass composer. Panels resize the canvas within a bounded grid; internal inspectors scroll independently. Source filters and primary correction update the scene; scopes sample preview pixels; QC reports illustrative pass/warn states. Reduced motion removes transitions and animation.

The original is preserved byte-for-byte in [prototype-v1-backup.html](studio-ui/prototype-v1-backup.html), checked against the staged original. [REDESIGN-VERIFICATION.json](REDESIGN-VERIFICATION.json) archives four completed serial job receipts, their captured output and validated SHA-256 hashes, source hashes, 37 layout measurements, and hashes for the seven reviewed screenshots.

Screenshots and intermediate logs were generated in C: system temp and inspected. Execution policy rejected removal of the seven task-owned temporary directories with "blocked by policy"; no deletion was executed or retried. Those temporary files remain. Re-run `python scripts/verify_ui.py` from `ai-harness` to generate fresh screenshot output; optional `--output` accepts a new directory beneath C: system temp. The existing temporary Cargo cache was reused and retained. C: remained above 40 GiB free.

Changes remain within ai-harness. The running obs64.exe, separate LogicCut checkout, RVM directory, and D: were not accessed or modified. Existing staged implementation work was preserved; no commit was made.

The shared toolkit README/help/resource snapshot were read. Its reservation failed before launch because its existing roots configuration references a missing unrelated septic directory. That configuration was unchanged. The existing scripts/verify_phase1.py supplied explicit receipts and serial hash verification instead.

Design reference inspection used Mobbin's [ChatGPT composer/sidebar](https://mobbin.com/screens/44ae986b-cc6f-412f-a5db-bd13f0842f9c), [Claude artifact workspace](https://mobbin.com/screens/93d5daee-b553-4a70-b7ad-efdce0e6d7a9), and [Linear command-menu reference](https://mobbin.com/screens/1e783aca-8b8e-4ae5-994d-284a8ddae491), together with the spec's supplied panel patterns. No reference assets are embedded in the prototype.
