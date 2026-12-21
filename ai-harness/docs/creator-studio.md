# Creator production controls

All implementation code is original and follows the requested feature behavior.
No videorc implementation files were read, copied, or translated.

## Session controls

Live includes Hide Screen, quick markers, 30/60-second replay clips, takeover and
countdown controls, and sound pads. Audio shares the same soundboard. Marker
titles can be renamed or deleted, with the last 20 changes available to undo
(also bounded by total marker count). `Ctrl+Shift+M` adds a marker;
`Ctrl+Alt+H` toggles screen privacy; `/marker title` works in Ask/Command and chat.
Sound pad hotkeys use `Alt+1` through `Alt+9` to preserve the six room shortcuts.

Hide Screen suppresses display/window/game capture across registered scenes and
restores previous visibility when cleared. It keeps microphones and cameras
running. Capture mutations are serialized with this toggle and refused while
privacy or a takeover is active. Takeovers use OBS color/media/text sources and
are applied to newly created scenes. Sound pads use OBS media sources, route to
tracks 1 and 3, and support play once, play/stop and loop.

Session annotations/configuration persist in `target/session-studio.json` with
validated output boundaries and atomic replacement. A malformed state is
reported without overwriting it. The owner reapplies stored privacy/takeovers
before monitoring starts; countdowns use a wall clock across restarts. Sounds
start stopped. Restoration errors are reported in session state. Marker sidecars are
exclusive new `<recording>.markers.json` files in `target/recordings`; they use
the original recording clock. Replay rendering uses the last readable 30 or 60
seconds of the latest recording and adds a clip mark only after a successful job.
If an in-progress container is not readable yet, the job reports failure.

## Watchdog

The pure state machine accepts timestamped `WatchdogSignals` and configurable
thresholds, including a five-second startup grace. It checks muted microphone,
silent full mix, black/stopped picture, stalled rendering, destination failure,
low bitrate, A/V drift and a long privacy/takeover hold. Alerts can be active,
acknowledged, snoozed for ten minutes, or snoozed for the current session. A
measured recovery clears an alert. Missing telemetry retains an existing alert
and marks its signal unavailable instead of claiming recovery.

The runtime monitor runs once per second and shuts down with Studio. Full-mix
RMS is read from the actual track-3 program mix; video luma/change detection
samples 64 pixels per callback without allocations. Destination statistics use
the active simulcast outputs. A/V skew remains unknown when no skew measurement
is supplied; it is never inferred from configured source sync offsets. Explicit
`watchdog_eval` signals can supply that measurement. Static scenes can correctly
produce a stopped-picture warning; the alert has acknowledgement and snooze
controls.

## LogicCut bridge

Five processing presets are advertised: `crispvoice`, `speaker-switch`,
`silence-trim`, `clean-cut`, and `condensed`. The last two import
`logiccut.clean_cut` from the existing LogicCut installation. They accept inline
`markers`, a validated `markers_file` in `target/recordings`, and optional
`target_seconds` (900 by default). Outputs and receipts live in
`target/logiccut-jobs/<uuid>`; scratch work stays in the designated C: task
directory. Originals and existing derived exports are never overwritten.

The [versioned LogicCut payload](../integrations/logiccut/README.md) accompanies
the installed, non-Git LogicCut files. Run `python scripts/verify_clean_cut_sync.py`
to compare both files to their committed hashes.

## External agents

Connect External Agent (MCP) is available in the persistent room panel. It shows
Claude Desktop, Cursor, Codex, and VS Code snippets before installation. The
installer changes only `logiccut-studio`, preserves unrelated settings, keeps
the three newest timestamped backups, and refuses malformed/commented files
and config links. Disposable override files must be JSON/TOML inside `target`.
No shared authentication file is part of this installer.

The configured command is the built `logiccut-mcp` binary with
`--studio-root <ai-harness>`. Start Studio before connecting an external agent.
The stdio proxy reads Studio's local connection receipt and sends requests to
its authenticated loopback gateway; it does not create another OBS session.
The standalone MCP simulator reports that these session tools require the
running Studio connection.

Added tools: `watchdog_status`, `handle_watchdog_alert`, `add_session_marker`,
`list_session_markers`, `set_hide_screen`, `set_takeover`, `play_sound`,
`stop_sounds`, and `run_clean_cut`.

Configuration formats follow the primary
[MCP local-server guide](https://modelcontextprotocol.io/docs/2026-07-28/develop/connect-local-servers),
[VS Code MCP reference](https://code.visualstudio.com/docs/agents/reference/mcp-configuration),
and the installed Codex/Cursor conventions. File-backed filtergraphs use
[FFmpeg's argument-file syntax](https://ffmpeg.org/ffmpeg.html).

## Verification

Run the LogicCut runtime's `pytest tests/test_clean_cut.py -v`, then `cargo fmt
--check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test
--workspace`. Build both binaries with `cargo build --workspace` before running
the UI and stdio integration verifiers.

`scripts/verify_creator_studio.py` exercises real HTTP, stdio MCP and FFmpeg with
synthetic capture and temporary agent config overrides. The existing
`scripts/verify_ui.py` checks six rooms in both themes at four sizes with the
agent drawer open/closed. `scripts/verify_bridges.py` retains its real isolated
subscription probe. Set `LOGICCUT_VERIFY_EXE` to the freshly built executable,
and set `TEMP`/`TMP` to the task scratch directory. Verification reports state
whether capture is synthetic; these checks do not certify physical devices,
destination broadcasts, or external-agent application restarts.
