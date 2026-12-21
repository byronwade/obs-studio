"""Verify Phase 4 using the actual native Tauri/WebView2 app and camera IPC.
Only the child launched here is controlled. The user's obs64.exe is untouched.
"""
import json
import os
from pathlib import Path
import socket
import subprocess
import time
import urllib.request
import uuid
from playwright.sync_api import sync_playwright

ROOT=Path(__file__).resolve().parents[1]

def main():
    output=ROOT/'target/phase4'
    output.mkdir(exist_ok=True,parents=True)
    with socket.socket() as s:
        s.bind(('127.0.0.1',0));port=s.getsockname()[1]
    env=dict(os.environ,WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f'--remote-debugging-port={port} --disable-background-networking --no-first-run')
    # A running desktop session can own the normal WebView2 profile with
    # different browser arguments. Verification gets a new, isolated profile.
    env['WEBVIEW2_USER_DATA_FOLDER']=str(output/'webview-profiles'/uuid.uuid4().hex)
    env.pop('LOGICCUT_MOCK_OBS',None)
    errors=[];external=[];geometry=[];http_errors=[];report={'passed':False,'http_errors':http_errors}
    local_http=urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with (output/'desktop-stdout.log').open('w') as stdout,(output/'desktop-stderr.log').open('w') as stderr:
        child=subprocess.Popen([str(ROOT/'target/debug/logiccut-studio.exe'),'--verify-ui'],cwd=ROOT,env=env,stdout=stdout,stderr=stderr,creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            deadline=time.monotonic()+60
            while True:
                assert child.poll() is None, f'Native Tauri startup exited {child.returncode}; see desktop-stderr.log'
                try:
                    with local_http.open(f'http://127.0.0.1:{port}/json/version',timeout=1) as response:version=json.load(response)
                    break
                except OSError:
                    assert time.monotonic()<deadline,'WebView2 endpoint did not start'
                    time.sleep(.2)
            with sync_playwright() as p:
                browser=p.chromium.connect_over_cdp(version['webSocketDebuggerUrl'])
                context=browser.contexts[0]
                page=next(pg for pg in context.pages if 'prototype.html' in pg.url)
                page.on('pageerror',lambda e:errors.append(str(e)))
                page.on('console',lambda m:errors.append({'text':m.text,'location':m.location}) if m.type=='error' else None)
                page.on('response',lambda r:http_errors.append({'url':r.url,'status':r.status}) if r.status>=400 else None)
                page.on('request',lambda r:external.append(r.url) if r.url.startswith(('http:','https:','ws:','wss:')) and not any(host in r.url for host in ['tauri.localhost','ipc.localhost','127.0.0.1']) else None)
                def wait(expression,timeout=20000):
                    # Re-evaluate through CDP on each poll. WebView2 applies CSP
                    # to eval() inside Playwright's in-page waitForFunction loop.
                    until=time.monotonic()+timeout/1000
                    while not page.evaluate(expression):
                        if time.monotonic()>=until:
                            report['state_on_failure']=page.evaluate('studio.getState()')
                            report['camera_note']=page.locator('#cameraNote').inner_text()
                            report['errors']=errors
                            page.screenshot(path=str(output/'desktop-failure.png'))
                            raise AssertionError(expression)
                        time.sleep(.1)
                page.wait_for_selector('#runtimeBadge' ,state='attached',timeout=30000)
                wait('() => studio.getState().liveFrame?.frames_rendered>0',timeout=20000)
                state=page.evaluate('studio.getState()')
                assert state['backend']=='native',state.get('runtime')
                assert not any(state[k] for k in ['leftOpen','rightOpen','timelineOpen','paletteOpen'])
                assert not state['steps'] and not state['messages'],'Startup must not emit unsolicited tool cards'
                assert 'initialization failed' not in page.locator('#aiNote').inner_text().lower()
                def invoke(name,args=None):
                    return page.evaluate('([name,args])=>window.__TAURI_INTERNALS__.invoke(name,args)',[name,args or {}])
                inventory=invoke('studio_list_cameras')
                for key in ['obs_live','droidcam_loaded','dshow_loaded','droidcam_source_created']:assert inventory[key],key
                assert any('c922' in c['name'].lower() for c in inventory['connected_cameras'])
                assert page.locator('#livePreviewImg').get_attribute('src').startswith((inventory['preview_url'],inventory['preview_url'].replace('/preview.mjpg','/frame.jpg')))
                with local_http.open(inventory['preview_url'].replace('/preview.mjpg','/health'),timeout=5) as response:health=json.load(response)
                assert health['frames_rendered']>0 and health['obs_live']
                for key in ['obs64_running','droidcam_reachable','droidcam_busy_by_obs']:assert isinstance(health[key],bool),key
                if health['droidcam_busy_by_obs']:
                    assert 'OBS Studio is currently connected' in page.locator('#monitorStatusText').inner_text()
                    assert 'Close OBS Studio' in page.locator('#monitorHint').inner_text()
                page.locator('#useC922Quick').click()
                wait('() => !studio.getState().busy && studio.getState().liveFrame?.active_camera?.kind==="dshow_input"',timeout=20000)
                deadline=time.monotonic()+5
                while time.monotonic()<deadline and not page.evaluate('studio.getState().liveFrame?.has_non_black_frame'):time.sleep(.1)
                frame=page.evaluate('studio.getState().liveFrame')
                non_black=bool(frame['has_non_black_frame'])
                if non_black:
                    assert page.locator('#livePreviewImg').is_visible()
                    assert not page.locator('#monitorStatus').is_visible()
                    assert 'Connected' in page.locator('#cameraBadge').inner_text()
                else:
                    # A camera already held by OBS/another app must stay honest.
                    assert not page.locator('#livePreviewImg').is_visible()
                    assert page.locator('#monitorStatus').is_visible()
                    assert 'Waiting for camera' in page.locator('#cameraBadge').inner_text()
                    assert 'Waiting for c922' in page.locator('#monitorStatusText').inner_text()
                assert frame['frames_rendered']>10 and frame['fps']>=20,frame
                page.screenshot(path=str(output/('desktop-live-c922.png' if non_black else 'desktop-camera-waiting.png')))
                display=next(c for c in inventory['connected_cameras'] if c['kind']=='monitor_capture')
                page.locator('#cameraList').get_by_role('button',name=display['name'],exact=True).click()
                wait('() => !studio.getState().busy && studio.getState().liveFrame?.active_camera?.kind==="monitor_capture" && studio.getState().liveFrame?.has_non_black_frame',timeout=20000)
                wait('() => document.getElementById("livePreviewImg").naturalWidth>0 && !document.getElementById("livePreviewImg").hidden')
                assert not page.locator('#monitorStatus').is_visible()
                display_frame=page.evaluate('studio.getState().liveFrame')
                assert display_frame['fps']>=20,display_frame
                with local_http.open(inventory['preview_url'].replace('/preview.mjpg','/frame.jpg?t=desktop'),timeout=5) as response:
                    jpeg=response.read()
                    assert response.headers['Content-Type']=='image/jpeg'
                    assert response.headers['Cache-Control']=='no-store'
                    assert response.headers['Access-Control-Allow-Origin']=='*'
                assert jpeg.startswith(b'\xff\xd8\xff') and jpeg.endswith(b'\xff\xd9')
                # Force the stalled multipart condition against the actual WebView2
                # and native HTTP server, then require a decoded fallback image.
                page.evaluate('''() => {
                    const image=document.getElementById('livePreviewImg');
                    const width=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'naturalWidth').get;
                    Object.defineProperty(image,'naturalWidth',{configurable:true,get(){return this.src.includes('/preview.mjpg')?0:width.call(this)}});
                    previewUrl=null;applyLivePreview(studio.getState().liveFrame);
                }''')
                wait('() => document.getElementById("livePreviewImg").src.includes("/frame.jpg?t=") && document.getElementById("livePreviewImg").naturalWidth===1280 && !document.getElementById("livePreviewImg").hidden')
                assert not page.locator('#monitorStatus').is_visible()
                page.evaluate('delete document.getElementById("livePreviewImg").naturalWidth')
                page.screenshot(path=str(output/'desktop-live-display.png'))
                page.locator('[data-close="left"]').click()
                for width,height in [(1440,900),(1280,800),(1920,1080),(1024,680)]:
                    page.evaluate('([w,h])=>window.__TAURI__.window.getCurrentWindow().setSize(new window.__TAURI__.dpi.LogicalSize(w,h))',[width,height])
                    page.wait_for_timeout(400)
                    metrics=page.evaluate('''() => {const rect=id=>document.getElementById(id).getBoundingClientRect().toJSON();return {width:innerWidth,height:innerHeight,title:rect('titlebar'),composer:rect('promptForm'),scrollWidth:document.documentElement.scrollWidth,scrollHeight:document.documentElement.scrollHeight}}''')
                    assert metrics['title']['y']==0 and metrics['title']['height']==40,metrics
                    assert metrics['composer']['bottom']<=metrics['height'] and metrics['composer']['y']>=40,metrics
                    assert metrics['scrollHeight']<=metrics['height'] and metrics['scrollWidth']<=metrics['width'],metrics
                    geometry.append(metrics)
                assert invoke('studio_window_is_maximized') is False
                page.locator('#windowMaximize').click()
                wait('() => document.getElementById("windowMaximize").getAttribute("aria-label")==="Restore window"')
                assert invoke('studio_window_is_maximized') is True
                page.screenshot(path=str(output/'desktop-maximized.png'))
                assert page.evaluate('document.getElementById("promptForm").getBoundingClientRect().bottom<=innerHeight')
                page.locator('#windowMaximize').click()
                assert invoke('studio_window_is_maximized') is False
                # Verify titlebar double-click takes the same native IPC route.
                page.locator('.project').dblclick()
                wait('() => document.getElementById("windowMaximize").getAttribute("aria-label")==="Restore window"')
                assert invoke('studio_window_is_maximized') is True
                page.locator('#windowMaximize').click()
                invoke('studio_window_minimize')
                assert not errors,errors
                assert not http_errors,http_errors
                assert not external,external
                report.update(obs_live=True,cameras=inventory['connected_cameras'],native_controls=True,live_non_black_camera=non_black,honest_waiting_verified=not non_black,live_non_black_display=True,display_preview_fps=display_frame['fps'],webview_jpeg_fallback_verified=True,frame_jpeg_verified=True,preview_fps=frame['fps'],geometry=geometry,browser_errors=errors,external_requests=external)
                page.evaluate("setTimeout(()=>window.__TAURI_INTERNALS__.invoke('studio_window_close'),100);true")
                browser.close()
            child.wait(timeout=25)
            assert child.returncode==0,child.returncode
            report.update(passed=True,clean_shutdown=True)
        except Exception as error:
            report['failure']=repr(error)
            report['errors']=errors
            report['native_exit_code_on_failure']=child.poll()
            try:
                report['state_on_failure']=page.evaluate('studio.getState()')
                page.screenshot(path=str(output/'desktop-failure.png'))
            except Exception:pass
            raise
        finally:
            if child.poll() is None:
                # This is exclusively the verifier-owned child, never obs64.exe.
                child.terminate();child.wait(timeout=10)
            (output/'live-desktop.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
    print(json.dumps(report,indent=2))

if __name__=='__main__':main()
