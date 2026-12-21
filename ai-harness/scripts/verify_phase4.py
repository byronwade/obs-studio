"""Run Phase 4 acceptance serially and retain command exit/hash receipts locally."""
from datetime import datetime,timezone
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT=Path(__file__).resolve().parents[1]

def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()

def main():
    output=ROOT/'target/phase4'/datetime.now(timezone.utc).strftime('acceptance-%Y%m%dT%H%M%S')
    output.mkdir(parents=True,exist_ok=False)
    env=dict(os.environ,LIBCLANG_PATH=r'C:\Program Files\LLVM\bin')
    env.pop('LOGICCUT_MOCK_OBS',None)
    env.pop('LOGICCUT_OBS_LOG',None)
    commands=[('cargo-test',['cargo','test','--workspace']),
              ('cargo-build',['cargo','build','--bin','logiccut-studio']),
              ('probe-live',[str(ROOT/'target/debug/logiccut-studio.exe'),'--probe-live']),
              ('verify-ui',[sys.executable,'scripts/verify_ui.py']),
              ('live-desktop',[sys.executable,'scripts/verify_live_desktop.py'])]
    # Each run protects the current collection; an old run's hash may legitimately
    # predate changes made by the user in their own OBS session.
    config=Path(os.environ['APPDATA'])/'obs-studio/basic/scenes/Leaks_and_Logic.json'
    baseline={'path':str(config),'sha256':digest(config)}
    (output/'protected-config-before.json').write_text(json.dumps(baseline,indent=2),encoding='utf-8')
    receipts=[]
    report={'passed':False,'verified_utc':datetime.now(timezone.utc).isoformat(),'artifacts':str(output),'steps':receipts}
    try:
        for name,argv in commands:
            print('Running '+name,flush=True)
            start=time.monotonic()
            result=subprocess.run(argv,cwd=ROOT,env=env,capture_output=True,timeout=600)
            stdout=output/(name+'.stdout.log');stderr=output/(name+'.stderr.log')
            stdout.write_bytes(result.stdout);stderr.write_bytes(result.stderr)
            receipt={'name':name,'argv':argv,'status':'complete','exit_code':result.returncode,
                     'duration_seconds':round(time.monotonic()-start,3),'stdout':str(stdout),'stderr':str(stderr),
                     'stdout_sha256':digest(stdout),'stderr_sha256':digest(stderr)}
            receipts.append(receipt)
            print(json.dumps(receipt),flush=True)
            assert result.returncode==0,(name,result.stdout.decode(errors='replace')[-6000:],result.stderr.decode(errors='replace')[-6000:])
            if name=='cargo-test':
                summaries=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed',(result.stdout+result.stderr).decode(errors='replace'))
                assert summaries and all(int(failed)==0 for _,failed in summaries)
                report['rust_tests_passed']=sum(int(passed) for passed,_ in summaries)
            if name=='probe-live':
                probe=json.loads(result.stdout)
                for key in ['passed','obs_live','droidcam_loaded','dshow_loaded','droidcam_source_created','mjpeg_verified','frame_jpeg_verified','display_non_black_verified','clean_shutdown']:assert probe[key],key
                for key in ['droidcam_reachable','obs64_running','droidcam_busy_by_obs']:assert isinstance(probe[key],bool),key
                assert probe['droidcam_busy_by_obs']==(probe['droidcam_reachable'] and probe['obs64_running'] and not probe['health']['has_non_black_frame'])
                report['probe']=probe
            if name=='verify-ui':
                text=result.stdout.decode(errors='replace')
                browser=json.loads(text[text.index('{'):])
                assert browser['passed'] and not browser['html_errors'] and not browser['browser_errors'] and not browser['external_requests']
                report['ui']=browser
            if name=='live-desktop':
                report['desktop']=json.loads(result.stdout)
                assert report['desktop']['passed'] and report['desktop']['clean_shutdown']
        status=subprocess.run(['git','status','--short','--untracked-files=all'],cwd=ROOT.parent,capture_output=True,text=True,check=True).stdout
        report['git_status']=status.splitlines()
        assert all(line[3:].replace('"','').startswith('ai-harness/') for line in status.splitlines()),status
        report['protected_obs_config']={'path':baseline['path'],'sha256_before':baseline['sha256'],'sha256_after':digest(Path(baseline['path']))}
        assert report['protected_obs_config']['sha256_before']==report['protected_obs_config']['sha256_after'],'Protected OBS collection changed'
        report['passed']=True
    except Exception as error:
        report['failure']=repr(error)
        raise
    finally:
        (output/'verification.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        (ROOT/'target/phase4/latest-verification.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
    print(json.dumps({'passed':True,'failures':0,'rust_tests_passed':report['rust_tests_passed'],'artifacts':str(output)}),flush=True)

if __name__=='__main__':main()
