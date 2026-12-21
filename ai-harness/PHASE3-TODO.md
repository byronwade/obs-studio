# Phase 3

- [x] Read the full Phase 3 spec, toolkit guidance, and repository architecture.
- [x] Implement plugin discovery, ABI bindings, controller operations, native execution, MCP, IPC, prompts, and drawer UI.
- [x] Run the workspace tests, studio build, and browser verifier serially; fix failures and record evidence. Final result: 48 Rust tests passed, build passed, UI passed (64 layouts / 61 occlusion checks), Rust browser IPC bridge passed. See PHASE3-VERIFICATION.json.

All implementation files and verification receipts stay in ai-harness. Installed OBS assets and user collections/profiles are read-only references. Native operations use this process's opt-in host, never obs64.exe.
