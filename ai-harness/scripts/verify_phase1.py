"""Serial verification with explicit local receipts and C: temporary artifacts."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import uuid


def now():
    return datetime.now(timezone.utc).isoformat()


def run(argv, cwd, env, output, name):
    receipt = {"job": str(uuid.uuid4()), "argv": argv, "cwd": str(cwd), "started_utc": now(), "status": "running"}
    receipt_path = output / (name + ".receipt.json")
    receipt_path.write_text(json.dumps(receipt, indent=2), encoding="utf-8")
    stdout, stderr = output / (name + ".stdout.txt"), output / (name + ".stderr.txt")
    print("Running " + " ".join(argv), flush=True)
    started = time.monotonic()
    with stdout.open("wb") as out, stderr.open("wb") as err:
        child = subprocess.run(argv, cwd=cwd, env=env, stdout=out, stderr=err, check=False)
    receipt.update(status="complete", exit_code=child.returncode, stopped_utc=now(), duration_seconds=round(time.monotonic() - started, 3))
    receipt["stdout"] = {"path": str(stdout), "sha256": hashlib.sha256(stdout.read_bytes()).hexdigest()}
    receipt["stderr"] = {"path": str(stderr), "sha256": hashlib.sha256(stderr.read_bytes()).hexdigest()}
    receipt_path.write_text(json.dumps(receipt, indent=2), encoding="utf-8")
    print(f"{name}: exit {child.returncode}; receipt {receipt_path}", flush=True)
    if child.returncode:
        print(stdout.read_text(encoding="utf-8", errors="replace")[-12000:])
        print(stderr.read_text(encoding="utf-8", errors="replace")[-12000:])
        raise SystemExit(child.returncode)
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adopt-target", action="store_true", help="Relocate only this harness's existing target directory into the unique temporary verification directory.")
    parser.add_argument("--cargo-target-dir", type=Path, help="Reuse an existing Cargo cache beneath the C: system temporary directory.")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    output = Path(tempfile.mkdtemp(prefix="logiccut-phase1-verification-"))
    assert output.drive.lower() == "c:", output
    target = args.cargo_target_dir.resolve() if args.cargo_target_dir else output / "target"
    assert target.is_relative_to(Path(tempfile.gettempdir()).resolve()) and target.drive.lower() == "c:", target
    if args.adopt_target and (root / "target").is_dir():
        source = (root / "target").resolve()
        assert source.parent == root and source.name == "target", source
        assert target.resolve().parent == output.resolve() and not target.exists(), target
        shutil.move(str(source), str(target))
    env = dict(os.environ, LIBCLANG_PATH=r"C:\Program Files\LLVM\bin", CARGO_TARGET_DIR=str(target), PYTHONDONTWRITEBYTECODE="1")
    receipts = []
    for name, argv in [
        ("format", ["cargo", "fmt", "--all", "--", "--check"]),
        ("clippy", ["cargo", "clippy", "--workspace", "--all-targets", "--", "-D", "warnings"]),
        ("workspace-tests", ["cargo", "test", "--workspace"]),
        ("studio-ui", [sys.executable, "scripts/verify_ui.py"]),
    ]:
        receipts.append(run(argv, root, env, output, name))
    changes = subprocess.check_output(["git", "status", "--porcelain", "--untracked-files=all"], cwd=root.parent, text=True)
    assert all(line[3:].replace('\\', '/').startswith("ai-harness/") for line in changes.splitlines()), changes
    # Re-read every receipt and verify its captured output hashes, serially.
    for receipt in receipts:
        assert receipt["status"] == "complete" and receipt["exit_code"] == 0
        for stream in ["stdout", "stderr"]:
            assert hashlib.sha256(Path(receipt[stream]["path"]).read_bytes()).hexdigest() == receipt[stream]["sha256"]
    test_output = (output / "workspace-tests.stdout.txt").read_text(encoding="utf-8")
    counts = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed", test_output)
    assert counts and all(failed == "0" for _, failed in counts)
    report = {"verified_utc": now(), "passed": sum(int(passed) for passed, _ in counts), "failed": 0, "all_command_receipts_pass": True, "changes_confined_to": "ai-harness/", "temporary_artifacts": str(output), "receipts": receipts}
    (output / "verification.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    print(json.dumps({k: v for k, v in report.items() if k != "receipts"}, indent=2), flush=True)


if __name__ == "__main__":
    main()
