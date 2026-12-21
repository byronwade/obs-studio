"""Smoke-test the actual Tauri/WebView2 app and registered invoke/event paths.
The owned app is hidden, forced to safe mock capture, and closed after testing.
"""
from pathlib import Path
import json,os,subprocess,time,socket,urllib.request,shutil
from playwright.sync_api import sync_playwright
ROOT=Path(__file__).resolve().parents[1]
def main():
    assert shutil.disk_usage('C:/').free>40*2**30
    with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
    env=dict(os.environ,LOGICCUT_HEADLESS='1',WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f'--remote-debugging-port={port} --disable-background-networking --no-first-run')
    child=subprocess.Popen([str(ROOT/'target/debug/logiccut-studio.exe'),'--verify-ui'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        deadline=time.monotonic()+30
        while True:
            assert child.poll() is None,'Tauri exited during startup'
            try:
                with urllib.request.urlopen(f'http://127.0.0.1:{port}/json/version',timeout=1) as r:version=json.load(r)
                break
            except OSError:
                assert time.monotonic()<deadline,'WebView2 debug endpoint did not start'
                time.sleep(.2)
        errors=[];external=[]
        with sync_playwright() as p:
            browser=p.chromium.connect_over_cdp(version['webSocketDebuggerUrl'])
            context=browser.contexts[0]
            page=next(pg for pg in context.pages if 'prototype.html' in pg.url)
            page.on('pageerror',lambda e:errors.append(str(e)))
            page.on('request',lambda r:external.append(r.url) if r.url.startswith(('http:','https:')) and not any(host in r.url for host in ['tauri.localhost','ipc.localhost','127.0.0.1']) else None)
            page.wait_for_selector('#runtimeBadge',timeout=20000,state='attached')
            assert page.evaluate('Boolean(window.__TAURI_INTERNALS__?.invoke)')
            assert page.evaluate('studio.getState().backend')=='mock_fallback'
            # Real registration + permissions, not the headless adapter.
            result=page.evaluate("window.__TAURI_INTERNALS__.invoke('studio_list_scenes')");assert len(result['scenes'])==4
            page.evaluate("window.__events=[];window.__TAURI__.event.listen('studio-tool',e=>window.__events.push(e.payload))")
            page.evaluate("studio.submit('Route six audio tracks')")
            page.wait_for_function('!studio.getState().busy')
            assert page.evaluate('studio.getState().scenes[0].sources[0].tracks.length')==6
            page.wait_for_function('window.__events.some(e=>e.status==="complete")')
            events=page.evaluate('window.__events');assert any(e['status']=='running' for e in events)
            assert page.evaluate('studio.getState().steps.filter(s=>s.tool==="obs_set_audio_tracks").length')==1,'Events duplicated completed cards'
            page.evaluate("studio.submit('Switch to Intro Slate')");page.wait_for_function('!studio.getState().busy');assert page.evaluate('studio.getState().scene')==3
            frame=page.evaluate("window.__TAURI_INTERNALS__.invoke('studio_live_preview_frame')");assert frame['scene']=='Intro Slate'
            # The native badge must not introduce document overflow at target sizes.
            for width,height in [(1440,900),(1280,800),(1920,1080)]:
                page.set_viewport_size({'width':width,'height':height});page.wait_for_timeout(450)
                assert page.evaluate('document.documentElement.scrollWidth<=innerWidth && document.documentElement.scrollHeight<=innerHeight')
            assert not errors,errors
            assert not external,external
            report={'passed':True,'url':page.url,'invoke':True,'streamed_events':len(events),'browser_errors':errors,'external_requests':external,'desktop_sizes':3}
            # Close the window via its authorized Tauri core IPC so all native
            # state is dropped on the owner thread. Only this child is owned.
            page.evaluate("setTimeout(()=>window.__TAURI__.window.getCurrentWindow().close(),500);true")
            browser.close()
        child.wait(timeout=15)
        assert child.returncode==0,child.returncode
        print(json.dumps(report,indent=2))
    finally:
        if child.poll() is None:
            child.terminate();child.wait(timeout=10)
if __name__=='__main__':main()
