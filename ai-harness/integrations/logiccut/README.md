# LogicCut Clean Cut payload

LogicCut is deliberately not a Git repository. These two original source files
are the versioned delivery payload for its installed `logiccut/clean_cut.py` and
`tests/test_clean_cut.py`. The installed copies and this payload must have the
same SHA-256 values in `source-manifest.json`.

Run `python scripts/verify_clean_cut_sync.py` from `ai-harness` to check both
copies without writing to the installation. Do not initialize Git in LogicCut.

The implementation was written from the requested behavior specification.
No videorc implementation source was consulted, copied, or translated.

Clean Cut detects energy at 20 ms resolution and removes qualifying dead air.
Condensed preserves the first and last five seconds, all marker windows, and
then chooses the strongest remaining speech windows (at most eight seconds
each). Protected content can exceed the target; `target_exceeded` reports that
case. Energy is a selection heuristic and does not establish semantic quality.

Rendering writes a new MP4 or WAV and refuses all existing outputs. Video AAC
uses 48 kHz. Scratch decoding and filtergraph files live in
`C:/Users/bcw19/agent-tools/videorc-impl-20261221` and are removed on completion.
