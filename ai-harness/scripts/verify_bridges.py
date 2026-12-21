"""Read-only OAuth/model probe and real structured router through the release gateway."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[1]


def main():
    executable = Path(os.environ.get('LOGICCUT_VERIFY_EXE', ROOT/'target/release/logiccut-studio.exe'))
    metadata = ROOT/'target/phase6-server.json'
    metadata.unlink(missing_ok=True)
    env = dict(os.environ, LOGICCUT_MOCK_OBS='1')
    report = dict(passed=False, capture='mock; real local subscription', executable_sha256=hashlib.sha256(executable.read_bytes()).hexdigest())
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    child = subprocess.Popen([str(executable),'--serve-ui'],cwd=ROOT,env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=subprocess.CREATE_NO_WINDOW)
    api = None
    try:
        until = time.monotonic()+40
        while not metadata.exists():
            assert child.poll() is None and time.monotonic()<until, 'Gateway did not start'
            time.sleep(.1)
        parts = urllib.parse.urlsplit(json.loads(metadata.read_text())['url'])
        token = urllib.parse.parse_qs(parts.fragment)['token'][0]
        url = f'{parts.scheme}://{parts.netloc}/api'

        def api(op, args=None):
            request = urllib.request.Request(url,data=json.dumps(dict(op=op,args=args or {})).encode(),headers={'Content-Type':'application/json','X-Studio-Token':token})
            result = json.load(http.open(request,timeout=110))
            if not result['ok']:
                raise RuntimeError(result['error'])
            return result['result']

        status = api('subscription')
        report['subscription_before'] = {k:status[k] for k in ['connected','auth_mode','needs_refresh','availability','models']}
        direct = api('chat',dict(prompt='list scenes'))
        assert direct['cards'][0]['status']=='done' and direct['cards'][0]['tool']=='obs_list_scenes'
        report['structured_tool_router'] = dict(passed=True, engine=direct['engine'],tool='obs_list_scenes',status=direct['cards'][0]['status'])
        error = api('chat',dict(prompt='/obs_nonexistent {}'))
        assert error['cards'][0]['status']=='error'
        report['structured_error_card'] = True
        for model in ['gpt-6.1-sol','gpt-5.4']:
            started = time.monotonic()
            try:
                result = api('chat',dict(model=model,prompt='Read-only verification: inspect the available scenes by proposing exactly one obs_list_scenes call with empty arguments. Briefly acknowledge the result. Do not propose any write or capture operations.'))
                assert result['engine']=='ChatGPT subscription'
                assert result['cards'] and all(c['tool']=='obs_list_scenes' and c['status']=='done' for c in result['cards']),result
                report['live_model'] = dict(passed=True, model=model,engine=result['engine'],reply=result['reply'],tools=[dict(tool=c['tool'],status=c['status']) for c in result['cards']],wall_ms=round((time.monotonic()-started)*1000,2))
                break
            except Exception as exc:
                report.setdefault('model_attempts',[]).append(dict(model=model,passed=False,result=str(exc),wall_ms=round((time.monotonic()-started)*1000,2)))
        after = api('subscription')
        report['subscription_after'] = {k:after[k] for k in ['connected','auth_mode','needs_refresh']}
        report['logiccut'] = api('logiccut_inspect')
        assert report['logiccut']['repo_health']=='ready' and report['logiccut']['module_ready']
        report['account_probe']=api('subscription_probe')
        assert report['account_probe']['plan'] and report['account_probe']['models']
        assert report.get('live_model',{}).get('passed'), 'No real subscription turn completed'
        assert after['connected'] and not after['needs_refresh'], 'Working OAuth session must display Ready'
        report['passed'] = True
        report['live_model_available'] = report.get('live_model',{}).get('passed',False)
    finally:
        if api:
            try:
                api('shutdown')
            except Exception:
                pass
        try:
            child.wait(timeout=20)
        except subprocess.TimeoutExpired:
            child.terminate()
            child.wait(timeout=10)
        report['gateway_exit_code'] = child.returncode
        (ROOT/'target/phase8-bridges.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        print(json.dumps(report,indent=2))


if __name__ == '__main__':
    main()
