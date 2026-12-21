"""Synthetic creator workflow through real Rust HTTP, stdio MCP and FFmpeg.

No capture devices, external agent configs, original media, or shared credentials
are changed. Operator session state is restored even after a failed assertion.
"""
import hashlib
import json
import math
import os
from pathlib import Path
import struct
import subprocess
import time
import urllib.parse
import urllib.request
import uuid
import wave

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
SCRATCH = Path(r'C:/Users/bcw19/agent-tools/videorc-impl-20261221')


def main():
    work = SCRATCH / ('creator-verification-' + uuid.uuid4().hex)
    work.mkdir(parents=True)
    exe = Path(os.environ.get('LOGICCUT_VERIFY_EXE', ROOT/'target/debug/logiccut-studio.exe'))
    mcp = exe.with_name('logiccut-mcp.exe')
    report = dict(passed=False, checks=[], errors=[], backend='mock capture; real HTTP/MCP/FFmpeg',
                  executable_sha256=hashlib.sha256(exe.read_bytes()).hexdigest())
    session_path = ROOT/'target/session-studio.json'
    saved_session = session_path.read_bytes() if session_path.exists() else None
    # Isolate annotations from operator sessions, retaining their exact bytes.
    session_path.unlink(missing_ok=True)
    metadata = ROOT/'target/phase6-server.json'
    metadata.unlink(missing_ok=True)
    auth_home = work/'isolated-account'
    env = dict(os.environ, LOGICCUT_MOCK_OBS='1', LOGICCUT_AUTH_HOME=str(auth_home),
               TEMP=str(work), TMP=str(work), PYTHONDONTWRITEBYTECODE='1')
    log = (work/'gateway.log').open('w', encoding='utf-8')
    child = subprocess.Popen([str(exe),'--serve-ui'],cwd=ROOT,env=env,stdout=log,stderr=log,
                             creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    endpoint = token = None
    saved_settings = None
    outputs = []

    def check(condition, label):
        if not condition:
            raise AssertionError(label)
        report['checks'].append(label)

    def api(op, args=None):
        req=urllib.request.Request(endpoint+'/api',data=json.dumps(dict(op=op,args=args or {})).encode(),
                                   headers={'Content-Type':'application/json','X-Studio-Token':token})
        result=json.load(http.open(req,timeout=40))
        if not result['ok']:
            raise RuntimeError(result['error'])
        return result['result']

    def wait_job(job):
        until = time.monotonic()+90
        while time.monotonic()<until:
            state=api('logiccut_jobs')[job['id']]
            if state['status'] in ('done','error'):
                check(state['status']=='done', 'Worker '+job['id']+' completed: '+str(state.get('result',{}).get('error','')))
                result=state['result']
                outputs.append(Path(result['output']))
                return result
            time.sleep(.15)
        raise AssertionError('Worker timeout')

    try:
        deadline=time.monotonic()+45
        while not metadata.exists():
            assert child.poll() is None and time.monotonic()<deadline,'Gateway startup failed'
            time.sleep(.05)
        url=json.loads(metadata.read_text())['url']
        parts=urllib.parse.urlsplit(url);token=urllib.parse.parse_qs(parts.fragment)['token'][0]
        endpoint=f'{parts.scheme}://{parts.netloc}'
        boot=api('bootstrap')
        saved_settings=boot['settings']
        check(boot['studio']['obs_mode']!='native','No physical capture devices opened')
        check(len(boot['logiccut']['presets'])==5,'Five processing presets')
        rec_dir=ROOT/'target/recordings';rec_dir.mkdir(exist_ok=True)
        source=rec_dir/('creator-fixture-'+uuid.uuid4().hex+'.wav')
        with wave.open(str(source),'wb') as f:
            f.setparams((1,2,16000,0,'NONE','not compressed'))
            data=bytearray()
            for i in range(40*16000):
                t=i/16000
                value=.2*math.sin(2*math.pi*220*t) if 2<t<8 or 12<t<19 or 24<t<29 or 34<t<38 else 0
                data.extend(struct.pack('<h',int(32767*value)))
            f.writeframes(data)
        fingerprint=hashlib.sha256(source.read_bytes()).hexdigest()
        marker=api('marker_add',dict(timestamp_s=21,title='Quiet evidence',kind='marker'))
        api('marker_add',dict(timestamp_s=33,title='Replay evidence',kind='clip_mark'))
        sidecar=api('marker_export_sidecar',dict(recording=str(source)))
        outputs.extend([source,Path(sidecar['output'])])
        for preset in ['clean-cut','condensed']:
            result=wait_job(api('logiccut_run',dict(preset=preset,config=dict(file=str(source),markers_file=sidecar['output'],target_seconds=18))))
            check(result['original_preserved'] and len(result['chapters'])==2,preset+' protects and remaps sidecar marks')
            subprocess.run(['ffmpeg','-nostdin','-v','error','-i',result['output'],'-f','null','-'],
                           capture_output=True,check=True,timeout=30,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
        check(hashlib.sha256(source.read_bytes()).hexdigest()==fingerprint,'Original WAV bytes preserved across bridge jobs')
        video=rec_dir/('creator-video-'+uuid.uuid4().hex+'.mp4')
        subprocess.run(['ffmpeg','-nostdin','-v','error','-f','lavfi','-i','color=c=blue:s=160x90:r=10:d=40',
                        '-i',str(source),'-c:v','libx264','-threads','1','-c:a','aac','-ar','48000','-t','40',str(video)],
                       capture_output=True,check=True,timeout=30,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
        outputs.append(video)
        video_sha=hashlib.sha256(video.read_bytes()).hexdigest()
        api('replay_config',dict(enabled=True,default_seconds=30))
        replay=wait_job(api('save_clip',dict(seconds=30)))
        check(replay['source_end_s']>=39.9 and any(m['kind']=='clip_mark' and m['title']=='Replay clip' for m in api('marker_list')),'Replay exports the recording tail and records a clip mark')
        check(hashlib.sha256(video.read_bytes()).hexdigest()==video_sha,'Replay keeps source video unchanged')
        # The stdio binary connects to the same process and state as HTTP and UI.
        requests=[dict(jsonrpc='2.0',id=1,method='initialize',params={}),
                  dict(jsonrpc='2.0',id=2,method='tools/list'),
                  dict(jsonrpc='2.0',id=3,method='tools/call',params=dict(name='list_session_markers',arguments={})),
                  dict(jsonrpc='2.0',id=4,method='tools/call',params=dict(name='set_hide_screen',arguments=dict(enabled=True))),
                  dict(jsonrpc='2.0',id=5,method='tools/call',params=dict(name='set_hide_screen',arguments=dict(enabled='unsafe')))]
        proc=subprocess.run([str(mcp),'--studio-root',str(ROOT)],input='\n'.join(json.dumps(r) for r in requests)+'\n',
                            text=True,capture_output=True,timeout=30,env=env,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
        check(proc.returncode==0 and not proc.stderr,'External stdio proxy exits cleanly')
        replies=[json.loads(line) for line in proc.stdout.splitlines()]
        check(len(replies[1]['result']['tools'])==52,'External MCP advertises all 52 tools')
        check(replies[2]['result']['structuredContent']['data'][0]['id']==marker['id'],'MCP shares the running session')
        check(api('session_state')['screen_hidden'],'MCP privacy action reaches shared gateway')
        check('error' in replies[4],'MCP rejects invalid argument types')
        api('hide_screen',dict(enabled=False))
        # Agent installation is exercised only against a disposable target config.
        config=ROOT/'target'/('creator-agent-'+uuid.uuid4().hex+'.json')
        config.write_text('{"mcpServers":{"preserved":{"command":"keep"}}}',encoding='utf-8')
        outputs.append(config)
        plan=api('agent_mcp_plan',dict(target='cursor',mcp_bin_path=str(mcp)))
        check(plan['writes'] is False and 'logiccut-studio' in plan['snippet'],'Agent plan is read-only and reviewable')
        api('agent_mcp_install',dict(target='cursor',mcp_bin_path=str(mcp),override_path=str(config)))
        check(json.loads(config.read_text())['mcpServers']['preserved']['command']=='keep','Gateway installer preserves other agents')
        outputs.extend(config.parent.glob(config.name+'.logiccut-*.bak'))
        with sync_playwright() as pw:
            browser=pw.chromium.launch(headless=True,channel='msedge')
            try:
                page=browser.new_page(viewport=dict(width=1440,height=900))
                page.on('pageerror',lambda e:report['errors'].append(str(e)))
                collecting=True
                page.on('requestfailed',lambda r:report['errors'].append('Network failure '+r.url.split('?')[0]) if collecting else None)
                page.on('response',lambda r:report['errors'].append('HTTP '+str(r.status)+' '+r.url.split('?')[0]) if collecting and r.status>=400 else None)
                page.on('console',lambda m:report['errors'].append(m.text) if collecting and m.type=='error' else None)
                page.goto(url,wait_until='domcontentloaded')
                until=time.monotonic()+30
                while not page.evaluate('Boolean(window.studio?.state?.session)'):
                    assert time.monotonic()<until,'UI startup failed'
                    page.wait_for_timeout(50)
                page.evaluate('studio.showRoom("live")')
                page.locator('#hideScreen').click()
                page.wait_for_selector('#screenHidden:not([hidden])')
                check(api('session_state')['screen_hidden'],'UI privacy toggle and indicator agree')
                page.locator('#hideScreen').click()
                # Recording is synthetic; no user devices or recording files are touched.
                page.locator('#recordButton').click()
                page.wait_for_timeout(250)
                recording=api('bootstrap')['studio']['recording']
                recording_path=Path(recording['config']['output_path'])
                outputs.extend([recording_path,recording_path.with_suffix('.studio.json')])
                page.locator('#main').focus();page.keyboard.press('Control+Shift+m')
                page.wait_for_timeout(200)
                check(len(api('marker_list'))==4,'Marker keyboard shortcut reaches Rust')
                page.locator('#commandSearch').fill('/marker Command evidence')
                page.keyboard.press('Shift+Enter');page.wait_for_timeout(250)
                check(any(m['title']=='Command evidence' for m in api('marker_list')),'Command bar /marker adds a titled mark')
                page.locator('#recordButton').click()
                page.locator('#takeoverControls').click();page.get_by_label('Takeover',exact=True).select_option('brb')
                page.get_by_role('button',name='Set takeover',exact=True).click();page.wait_for_timeout(200)
                check(api('session_state')['takeover']['kind']=='brb','UI takeover control reaches OBS gateway')
                page.locator('#takeoverControls').click();page.get_by_role('button',name='Clear takeover and countdown',exact=True).click()
                page.locator('#watchdogBadge').click()
                check(page.locator('#watchdogPopover').is_visible(),'Watchdog badge opens accessible popover')
                page.keyboard.press('Escape')
                page.evaluate('studio.showRoom("edit")')
                check(page.locator('#cleanCutQuick').is_visible() and page.locator('#condensedQuick').is_visible(),'Edit has one-click processing controls')
                page.locator('#connectAgents').click();page.locator('.agent-connect pre').filter(has_text='logiccut-studio').wait_for()
                check('logiccut-studio' in page.locator('.agent-connect pre').inner_text(),'Agent panel shows install snippet')
                page.keyboard.press('Escape')
                check(not report['errors'],'New UI flows have no JavaScript errors')
                page.evaluate('studio.showRoom("live")');page.screenshot(path=str(work/'live-creator.png'))
            finally:
                collecting=False
                browser.close()
        report['passed']=True
    except Exception as exc:
        report['failure']=str(exc)
        raise
    finally:
        if endpoint:
            try:
                if saved_settings:
                    api('settings',saved_settings)
                api('shutdown')
            except Exception:
                pass
        try:
            child.wait(timeout=20)
        except subprocess.TimeoutExpired:
            child.terminate();child.wait(timeout=10)
        log.close()
        if saved_session is None:
            session_path.unlink(missing_ok=True)
        else:
            session_path.write_bytes(saved_session)
        # All listed fixtures were uniquely created by this invocation inside target.
        for path in outputs:
            if path.resolve().is_relative_to((ROOT/'target').resolve()):
                path.unlink(missing_ok=True)
        report['gateway_exit_code']=child.returncode
        report['checks_passed']=len(report['checks'])
        (work/'report.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        (ROOT/'target/creator-studio-verification.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        print(json.dumps(report,indent=2))


if __name__=='__main__':
    main()
