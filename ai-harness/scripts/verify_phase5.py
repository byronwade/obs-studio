"""Serial Phase 5 acceptance, with immutable per-command output/exit receipts.
Run from ai-harness. Native checks use a separate OBS session and local devices.
"""
from datetime import datetime, timezone
import argparse
import hashlib
import json
import os
import shutil
import stat
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]

def extract_report(text):
    decoder = json.JSONDecoder()
    for offset, char in enumerate(text):
        if char == '{':
            try:
                value, end = decoder.raw_decode(text[offset:])
                if isinstance(value, dict) and 'passed' in value and not text[offset+end:].strip():
                    return value
            except json.JSONDecodeError:
                pass
    raise ValueError('No final JSON report in stdout')

def trim_build_cache():
    """Remove regenerable compiler output, retaining binaries, source and evidence."""
    target=(ROOT/'target').resolve()
    folders=[target/rel for rel in ['debug/deps','debug/build','release/deps','release/build']]
    kept={str(p):hashlib.sha256(p.read_bytes()).hexdigest()
          for profile in ['debug','release'] for p in (target/profile).glob('*.exe')}
    count=0
    for folder in folders:
        assert folder.resolve().is_relative_to(target) and folder.resolve()!=target
        if not folder.exists():
            continue
        stack=[folder]
        while stack:
            for entry in os.scandir(stack.pop()):
                info=entry.stat(follow_symlinks=False)
                assert not getattr(info,'st_file_attributes',0)&stat.FILE_ATTRIBUTE_REPARSE_POINT, entry.path
                assert Path(entry.path).resolve().is_relative_to(target), entry.path
                if entry.is_dir(follow_symlinks=False):
                    stack.append(Path(entry.path))
                else:
                    count+=1
    before=shutil.disk_usage(ROOT).free
    for folder in folders:
        if folder.exists():
            shutil.rmtree(folder)
    assert all(hashlib.sha256(Path(p).read_bytes()).hexdigest()==h for p,h in kept.items())
    return {'kind':'regenerable Cargo cache cleanup','folders':[str(p) for p in folders],
            'files':count,'retained_binary_sha256':kept,'free_before':before,'free_after':shutil.disk_usage(ROOT).free}

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--trim-build-cache',action='store_true',help='After a successful build, clear only regenerable compiler caches; keep executables, source and verification evidence')
    options=parser.parse_args()
    run = ROOT / 'target' / 'phase5-verification' / datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%S%fZ')
    run.mkdir(parents=True)
    temporary = ROOT / 'target' / 'phase5-temp'
    temporary.mkdir(exist_ok=True)
    env = os.environ | {'LIBCLANG_PATH': r'C:\Program Files\LLVM\bin', 'CARGO_BUILD_JOBS': '4',
                        'TEMP': str(temporary), 'TMP': str(temporary)}
    steps = [('tests', ['cargo', 'test', '--workspace']),
             ('build', ['cargo', 'build', '--release', '--bin', 'logiccut-studio']),
             ('probe', [str(ROOT/'target/release/logiccut-studio.exe'), '--probe-live']),
             ('benchmark', [str(ROOT/'target/release/logiccut-studio.exe'), '--benchmark-live']),
             ('ui', ['python', 'scripts/verify_ui.py'])]
    receipt = {'cwd': str(ROOT), 'started_utc': datetime.now(timezone.utc).isoformat(), 'passed': False, 'steps': []}
    receipt_path = run/'receipt.json'
    print('Phase 5 receipt: '+str(receipt_path), flush=True)
    for name, argv in steps:
        print('Running '+name+': '+subprocess.list2cmdline(argv), flush=True)
        out, err = run/(name+'.stdout.log'), run/(name+'.stderr.log')
        start = time.monotonic()
        with out.open('wb') as stdout, err.open('wb') as stderr:
            child = subprocess.run(argv, cwd=ROOT, env=env, stdout=stdout, stderr=stderr,
                                   creationflags=subprocess.CREATE_NO_WINDOW if os.name=='nt' else 0)
        result = {'name': name, 'argv': argv, 'exit_code': child.returncode, 'elapsed_seconds': time.monotonic()-start,
                  'stdout': str(out), 'stderr': str(err),
                  'stdout_sha256': hashlib.sha256(out.read_bytes()).hexdigest(),
                  'stderr_sha256': hashlib.sha256(err.read_bytes()).hexdigest(), 'passed': child.returncode==0}
        try:
            text=out.read_text(encoding='utf-8-sig',errors='replace')
            if child.returncode==0 and name in ['probe','benchmark','ui']:
                report=extract_report(text)
                result['report']=report
                assert report['passed'] is True
                if name=='probe':
                    assert all(report[key] is True for key in ['obs_live','droidcam_loaded','dshow_loaded','mjpeg_verified'])
                if name=='benchmark':
                    assert report['dropouts']==0 and report['sustained_fps']>=20 and report['avg_encode_ms']<5
                    assert report['duration_seconds']>=15 and report['non_black_frames']>0
                if name=='ui':
                    assert not report['html_errors'] and not report['browser_errors'] and not report['external_requests']
            elif name=='tests' and child.returncode==0:
                import re
                results=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed',text)
                assert results and all(int(failed)==0 for _,failed in results)
                result['tests_passed']=sum(int(passed) for passed,_ in results)
        except Exception as error:
            result['passed']=False
            result['validation_error']=repr(error)
        receipt['steps'].append(result)
        receipt_path.write_text(json.dumps(receipt,indent=2),encoding='utf-8')
        print(f'{name}: exit={child.returncode}, passed={result["passed"]}, seconds={result["elapsed_seconds"]:.1f}',flush=True)
        if result['passed'] and name=='build' and options.trim_build_cache:
            receipt['cache_maintenance']=trim_build_cache()
            receipt_path.write_text(json.dumps(receipt,indent=2),encoding='utf-8')
            print('Retained executables; cleared regenerable compiler caches for the UI disk reserve',flush=True)
        if not result['passed']:
            print(out.read_text(encoding='utf-8-sig',errors='replace')[-5000:],flush=True)
            print(err.read_text(encoding='utf-8-sig',errors='replace')[-5000:],flush=True)
            return 1
    receipt['passed']=True
    receipt['finished_utc']=datetime.now(timezone.utc).isoformat()
    receipt_path.write_text(json.dumps(receipt,indent=2),encoding='utf-8')
    print(json.dumps({'passed':True,'receipt':str(receipt_path),'tests_passed':receipt['steps'][0]['tests_passed'],
                      'benchmark':receipt['steps'][3]['report']},indent=2),flush=True)
    return 0

if __name__=='__main__':
    sys.exit(main())
