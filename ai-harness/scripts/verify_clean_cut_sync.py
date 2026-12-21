"""Check the committed payload against the non-Git LogicCut installation."""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LOGICCUT = Path(r'C:/Users/bcw19/Documents/Codex/2026-12-11/i-need-a-lot-of-videos/logiccut')


def main():
    payload = ROOT/'integrations/logiccut'
    manifest = json.loads((payload/'source-manifest.json').read_text(encoding='utf-8'))
    expected = {'logiccut/clean_cut.py', 'tests/test_clean_cut.py'}
    if set(manifest) != expected:
        raise ValueError('Unexpected Clean Cut payload files')
    for name, digest in manifest.items():
        for root in (payload, LOGICCUT):
            actual = hashlib.sha256((root/name).read_bytes()).hexdigest()
            if actual != digest:
                raise ValueError(f'Clean Cut source differs: {root/name}')
    print(json.dumps(dict(passed=True, files=len(expected), deployment=str(LOGICCUT), hashes=manifest), indent=2))


if __name__ == '__main__':
    main()
