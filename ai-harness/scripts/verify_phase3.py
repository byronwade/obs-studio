"""Serial Phase 3 verification with workspace-local command receipts."""
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    started = datetime.now(timezone.utc)
    artifacts = ROOT / "target" / "phase3-verification" / started.strftime("%Y%m%dT%H%M%S%f")
    artifacts.mkdir(parents=True, exist_ok=False)
    report = {"started_utc": started.isoformat(), "cwd": str(ROOT), "commands": [], "passed": False}
    env = os.environ.copy()
    env["LIBCLANG_PATH"] = r"C:\Program Files\LLVM\bin"
    report["LIBCLANG_PATH"] = env["LIBCLANG_PATH"]
    collection = Path(os.environ["APPDATA"]) / "obs-studio/basic/scenes/Leaks_and_Logic.json"
    before = sha(collection)
    profile_root=Path(os.environ["APPDATA"]) / "obs-studio/basic/profiles"
    profile_before={str(p):sha(p) for p in profile_root.glob("*/basic.ini") if p.is_file()}
    source_files=set()
    for pattern in ["Cargo.toml","Cargo.lock",".cargo/*.toml","crates/*/Cargo.toml","crates/*/build.rs","crates/*/src/*.rs","crates/*/tests/*.rs","studio-ui/*.html","studio-ui/*.js","scripts/*.py","scripts/*.json"]:
        source_files.update(p for p in ROOT.glob(pattern) if p.is_file())
    source_before={str(p.relative_to(ROOT)):sha(p) for p in sorted(source_files)}
    receipt = ROOT / "PHASE3-VERIFICATION.json"

    def persist():
        receipt.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")

    persist()
    checks = [("workspace-tests", ["cargo", "test", "--workspace"]),
              ("studio-build", ["cargo", "build", "--bin", "logiccut-studio"]),
              ("ui", [sys.executable, "scripts/verify_ui.py"]),
              ("rust-ui-bridge", [sys.executable, "scripts/verify_bridge.py"])]
    for label, argv in checks:
        path = artifacts / (label + ".log")
        print("Running " + " ".join(argv), flush=True)
        start = time.monotonic()
        with path.open("wb") as log:
            result = subprocess.run(argv, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, check=False)
        report["commands"].append({"name": label, "argv": argv, "exit_code": result.returncode,
                                  "duration_seconds": round(time.monotonic() - start, 3),
                                  "log": str(path.relative_to(ROOT)), "sha256": sha(path)})
        persist()
        print(f"{label}: exit {result.returncode}", flush=True)
        if result.returncode:
            print(path.read_text(encoding="utf-8", errors="replace")[-10000:], flush=True)
            return result.returncode
        if label == "workspace-tests":
            counts = re.findall(r"test result: ok\. (\d+) passed; (\d+) failed", path.read_text(encoding="utf-8"))
            report["rust_tests"] = {"passed": sum(int(a) for a, _ in counts), "failed": sum(int(b) for _, b in counts)}
            assert report["rust_tests"]["failed"] == 0 and report["rust_tests"]["passed"] >= 30
        elif label == "ui":
            text = path.read_text(encoding="utf-8")
            line = next(line for line in text.splitlines() if line.startswith("UI artifacts: "))
            ui_dir = Path(line.removeprefix("UI artifacts: ")).resolve()
            assert ui_dir.is_relative_to((ROOT / "target").resolve())
            ui = json.loads((ui_dir / "verification.json").read_text(encoding="utf-8"))
            assert ui["passed"] and not ui["html_errors"] and not ui["browser_errors"] and not ui["external_requests"]
            report["ui"] = {"passed": True, "html_errors": 0, "browser_errors": 0, "external_requests": 0,
                            "layout_checks": len(ui["geometry"]), "occlusion_checks": len(ui["panel_occlusion"]),
                            "receipt": str((ui_dir / "verification.json").relative_to(ROOT)),
                            "sha256": sha(ui_dir / "verification.json"), "disk": ui["disk"]}
        elif label == "rust-ui-bridge":
            bridge=json.loads(path.read_text(encoding="utf-8"))
            assert bridge["passed"] and not bridge["errors"] and not bridge["external_requests"]
            report["rust_ui_bridge"]=bridge
    status = subprocess.run(["git", "-C", str(ROOT.parent), "status", "--short", "--untracked-files=all"],
                            capture_output=True, text=True, check=True).stdout.splitlines()
    outside = [line for line in status if not line[3:].startswith("ai-harness/")]
    report["git"] = {"status": status, "outside_ai_harness": outside}
    report["live_collection"] = {"path": str(collection), "sha256_before": before, "sha256_after": sha(collection)}
    report["binary"] = {"path": "target/debug/logiccut-studio.exe", "sha256": sha(ROOT / "target/debug/logiccut-studio.exe")}
    report["source_files_unchanged"] = all((ROOT / p).is_file() and sha(ROOT / p)==digest for p,digest in source_before.items())
    report["source_sha256"] = source_before
    report["profile_files_unchanged"] = all(Path(p).is_file() and sha(Path(p))==digest for p,digest in profile_before.items())
    report["completed_utc"] = datetime.now(timezone.utc).isoformat()
    report["passed"] = report["source_files_unchanged"] and not outside and report["profile_files_unchanged"] and report["live_collection"]["sha256_after"] == before
    persist()
    print(json.dumps(report, indent=2), flush=True)
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
