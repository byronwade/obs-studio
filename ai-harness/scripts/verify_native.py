"""Real release/native capture, independent Preview, loopback RTMP and desktop handoff.

The script leaves its own visible window ready for real desktop screenshots.
Create target/phase7-native-close after capturing them to close it cleanly.
No external stream destinations are started; test media stays under target/.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import time
import urllib.request
import uuid

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]


def main():
    out = ROOT / 'target/phase7-native'
    out.mkdir(exist_ok=True)
    close = ROOT / 'target/phase7-native-close'
    close.unlink(missing_ok=True)
    ready = ROOT / 'target/phase7-native-ready.json'
    ready.unlink(missing_ok=True)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    executable = Path(os.environ.get('LOGICCUT_VERIFY_EXE', ROOT / 'target/release/logiccut-studio.exe'))
    env = dict(os.environ, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f'--remote-debugging-port={port} --disable-background-networking --no-first-run',
               WEBVIEW2_USER_DATA_FOLDER=str(out / 'webview-profiles' / uuid.uuid4().hex))
    env.pop('LOGICCUT_MOCK_OBS', None)
    report = dict(passed=False, checks=0, errors=[], executable=dict(path=str(executable), bytes=executable.stat().st_size,
                  sha256=hashlib.sha256(executable.read_bytes()).hexdigest()))
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    receivers = []
    targets = []
    browser = None
    saved_settings = None
    vault = ROOT/'target/phase6-destinations.json'
    vault_snapshot = vault.read_bytes() if vault.exists() else None

    def check(condition, label):
        if not condition:
            raise AssertionError(label)
        names=report.setdefault('check_names',[])
        if label not in names:
            names.append(label)
            report['checks'] += 1

    with (out/'stdout.log').open('w') as stdout, (out/'stderr.log').open('w') as stderr:
        child = subprocess.Popen([str(executable), '--phase6-live'], cwd=ROOT, env=env, stdout=stdout, stderr=stderr,
                                 creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            until = time.monotonic() + 120
            while True:
                check(child.poll() is None, 'Native child remains alive during startup')
                try:
                    version = json.load(http.open(f'http://127.0.0.1:{port}/json/version', timeout=1))
                    break
                except OSError:
                    if time.monotonic() > until:
                        raise AssertionError('WebView2 debug endpoint unavailable')
                    time.sleep(.2)
            with sync_playwright() as p:
                browser = p.chromium.connect_over_cdp(version['webSocketDebuggerUrl'])
                startup_cdp = browser.new_browser_cdp_session()
                until = time.monotonic()+45
                page = None
                while page is None:
                    startup_cdp.send('Target.getTargets')  # Pump page-created events in sync Playwright.
                    page = next((pg for ctx in browser.contexts for pg in ctx.pages if 'prototype.html' in pg.url), None)
                    if time.monotonic()>until:
                        raise AssertionError('Studio WebView did not navigate to prototype.html')
                    if page is None:
                        time.sleep(.2)
                startup_cdp.detach()
                page.on('pageerror', lambda e: report['errors'].append(str(e)))
                page.on('console', lambda m: report['errors'].append(m.text+' '+str(m.location)) if m.type == 'error' else None)
                page.on('response', lambda r: report['errors'].append(f'HTTP {r.status} {r.url.split("?")[0]}') if r.status >= 400 else None)

                page.on('requestfailed', lambda r: report.setdefault('cancelled_requests' if r.failure=='net::ERR_ABORTED' else 'request_failures',[]).append(dict(url=r.url.split('?')[0],failure=r.failure)))

                def api(op, args=None):
                    return page.evaluate('([op,args])=>window.__TAURI_INTERNALS__.invoke("studio_phase6",{op,args})', [op, args or {}])

                def tool(name, args=None):
                    return page.evaluate('([name,args])=>studio.tool(name,args)',[name,args or {}])

                def wait(expression, seconds=30):
                    until = time.monotonic()+seconds
                    while not page.evaluate(expression):
                        if time.monotonic() > until:
                            raise AssertionError(expression)
                        time.sleep(.15)

                wait('() => window.studio?.state?.preview?.has_non_black_frame', 45)
                page.evaluate('studio.showRoom("inputs")')
                report['embedded_ui']={}
                for asset in ['prototype.html','studio.js','studio.css']:
                    embedded=page.evaluate('async asset => (await fetch(asset)).text()',asset).replace('\r\n','\n')
                    source=(ROOT/'studio-ui'/asset).read_text(encoding='utf-8-sig').replace('\r\n','\n')
                    if asset!='prototype.html':check(embedded==source,'Embedded asset matches final source: '+asset)
                    else:check(page.locator('#rooms [data-room]').count()==6,'Native HTML has all six rooms')
                    report['embedded_ui'][asset]=hashlib.sha256(embedded.encode('utf-8')).hexdigest()
                boot = api('bootstrap')
                saved_settings = boot['settings']
                check(boot['studio']['obs_mode'] == 'native', 'Actual libobs backend')
                frame = api('preview')
                check('c922' in frame['active_camera']['name'].lower(), 'Live C922 selected')
                check(frame['has_non_black_frame'] and frame['fps'] >= 20, 'Sustained non-black camera frames')
                wait('() => document.getElementById("livePreviewImg").naturalWidth > 0 && !document.getElementById("livePreviewImg").hidden')
                mics = [m for m in boot['studio']['studio']['audio_sources'] if 'Shure MV7+' in m['name']]
                check(any(m['name'] == 'Microphone (2- Shure MV7+)' for m in mics), 'Exact Shure MV7+ source connected')
                samples = []
                for _ in range(20):
                    levels = api('preview')['source_levels_db']
                    samples.extend(row['db'] for row in levels if row['id'] in {m['id'] for m in mics} and row['available'])
                    time.sleep(.15)
                check(samples and max(samples) > -90, 'Shure produces real measured input')
                report['camera'] = {k: frame.get(k) for k in ['active_camera','fps','frames_rendered','non_black_frames','has_non_black_frame','frame_age_ms']}
                report['audio'] = dict(source=mics[0]['name'], samples=len(samples), min_dbfs=min(samples), max_dbfs=max(samples), individual_source_meter=True)
                camera_name=frame['active_camera']['name']
                lock=page.get_by_role('button',name='Toggle lock '+camera_name,exact=True)
                lock.click()
                wait('() => document.querySelector(`[aria-label="Toggle lock c922 Pro Stream Webcam"]`).getAttribute("aria-pressed")==="true"')
                lock.click()
                wait('() => document.querySelector(`[aria-label="Toggle lock c922 Pro Stream Webcam"]`).getAttribute("aria-pressed")==="false"')
                before={i['source']['id']:i['transform']['visible'] for i in api('preview')['layers']}
                solo=page.get_by_role('button',name='Solo source '+camera_name,exact=True)
                solo.click()
                wait('() => studio.state.sourceSoloId !== null')
                page.wait_for_timeout(300)
                solo.click()
                wait('() => studio.state.sourceSoloId === null')
                page.wait_for_timeout(500)
                after={i['source']['id']:i['transform']['visible'] for i in api('preview')['layers']}
                check(before==after,'Native source solo restores original visibility')
                report['native_source_controls']=dict(lock=True,unlock=True,solo_restore=True)
                page.evaluate('studio.showRoom("audio")')
                mic_solo=page.get_by_role('button',name='Solo '+mics[0]['name'],exact=True)
                mic_solo.click()
                wait('() => studio.state.micSoloId !== null')
                mic_solo.click()
                wait('() => studio.state.micSoloId === null')
                check(not next(m for m in api('bootstrap')['studio']['studio']['audio_sources'] if m['id']==mics[0]['id'])['audio']['muted'],'Native mic solo restores mute state')
                page.evaluate('studio.showRoom("live")')
                scene = tool('obs_create_scene', dict(name='Phase 7 independent preview'))
                tool('obs_add_source', dict(scene_id=scene['id'], name='Phase 7 blue slate', kind='color', settings=dict(color=0xffb04b22, width=1920, height=1080)))
                page.evaluate('studio.showRoom("live")')
                tool('obs_set_studio_mode', dict(enabled=True))
                tool('obs_set_preview_scene', dict(name='Phase 7 independent preview'))
                wait('() => studio.state.preview?.scene_preview?.has_non_black_frame && document.getElementById("scenePreviewImg").naturalWidth > 0')
                preview = api('preview')
                check(preview['scene_preview']['independent_view'] and preview['scene'] != preview['scene_preview']['scene'], 'Independent Preview and Program scenes')
                report['dual_preview'] = dict(program=preview['scene'], preview=preview['scene_preview']['scene'], fps=preview['scene_preview']['fps'], non_black=True)
                program_jpeg=http.open(preview['preview_url'].replace('preview.mjpg','frame.jpg'),timeout=5).read()
                preview_jpeg=http.open(preview['scene_preview']['preview_url'].replace('preview.mjpg','frame.jpg'),timeout=5).read()
                check(program_jpeg.startswith(b'\xff\xd8') and preview_jpeg.startswith(b'\xff\xd8') and hashlib.sha256(program_jpeg).digest()!=hashlib.sha256(preview_jpeg).digest(),'Preview and Program deliver distinct real JPEG frames')
                report['dual_preview'].update(program_jpeg_sha256=hashlib.sha256(program_jpeg).hexdigest(),preview_jpeg_sha256=hashlib.sha256(preview_jpeg).hexdigest())
                from PIL import Image
                from io import BytesIO
                before_pixel=Image.open(BytesIO(preview_jpeg)).convert('RGB').getpixel((480,270))
                api('grade',dict(scene='Phase 7 independent preview',source='Phase 7 blue slate',exposure=0,contrast=0,temperature=0,tint=0,saturation=0,look='warm'))
                page.wait_for_timeout(500)
                graded_jpeg=http.open(preview['scene_preview']['preview_url'].replace('preview.mjpg','frame.jpg'),timeout=5).read()
                after_pixel=Image.open(BytesIO(graded_jpeg)).convert('RGB').getpixel((480,270))
                report['native_grade_pixels']=dict(before=before_pixel,after=after_pixel,settings=api('preview')['scene_preview'])
                check(after_pixel[2]<before_pixel[2]-2,'Actual LUT changes independent native video pixels')
                report['native_grade_pixels']=dict(before=before_pixel,after=after_pixel)
                api('grade',dict(scene='Phase 7 independent preview',source='Phase 7 blue slate',exposure=0,contrast=0,temperature=0,tint=0,saturation=0,look='neutral'))
                page.locator('#fadeButton').click()
                wait('() => studio.state.preview.scene === "Phase 7 independent preview"')
                page.wait_for_timeout(600)
                check(api('preview')['scene']=='Phase 7 independent preview','Native Fade takes Preview to Program')
                page.locator('#cutButton').click()
                wait('() => studio.state.preview.scene === "Program"')
                check(api('preview')['scene']=='Program','Native Cut returns the live camera scene')
                report['native_transitions']=dict(fade=True,cut=True)
                tool('obs_set_studio_mode', dict(enabled=False))
                tool('obs_select_camera', dict(device_id='monitor_capture', name='Display Capture'))
                wait('() => studio.state.preview?.active_camera?.kind === "monitor_capture" && studio.state.preview?.has_non_black_frame')
                report['display_capture'] = dict(non_black=True, fps=api('preview')['fps'])
                camera = next(c for c in tool('obs_list_cameras')['connected_cameras'] if 'c922' in c['name'].lower())
                tool('obs_select_camera', camera)
                wait('() => studio.state.preview?.active_camera?.kind === "dshow_input" && studio.state.preview?.has_non_black_frame')
                page.evaluate('studio.showRoom("color")')
                page.locator('#captureBefore').click()
                wait('() => document.getElementById("beforeImg").naturalWidth > 0')
                grade = api('grade', dict(scene=api('preview')['scene'], source=camera['name'], exposure=0.15, contrast=0.1, temperature=0.2, tint=-0.1, saturation=0.1, look='warm'))
                check(grade['native_filter'] == 'color_filter_v2', 'Native primaries and LUT apply')
                source = next(i['source'] for i in api('preview')['layers'] if i['source']['name']==camera['name'])
                check(any(f['name']=='Studio look' for f in source['filters']), 'Native LUT retained in source filter pipeline')
                api('grade', dict(scene=api('preview')['scene'], source=camera['name'], exposure=0, contrast=0, temperature=0, tint=0, saturation=0, look='neutral'))
                page.evaluate('studio.showRoom("audio")')
                page.locator('#abEnhanced').click()
                wait('() => document.getElementById("abEnhanced").getAttribute("aria-pressed")==="true"')
                page.locator('#abOriginal').click()
                wait('() => document.getElementById("abOriginal").getAttribute("aria-pressed")==="true"')
                report['room_pipeline_controls'] = dict(color_filter=True,lut=True,before_frame=True,audio_ab=True)
                page.evaluate('studio.showRoom("live")')
                started = tool('obs_start_recording')
                report['recording_preview'] = api('preview')
                page.wait_for_timeout(3500)
                check(page.locator('#recordClock').inner_text()!='00:00:00','Recording clock reflects actual elapsed take time')
                stopped = tool('obs_stop_recording')
                report['recording'] = dict(started=started, stopped=stopped)
                check(not stopped.get('active', True), 'Native recording stops and flushes')
                recording_path = Path(stopped['config']['output_path'])
                media = json.loads(subprocess.check_output(['ffprobe','-v','error','-show_streams','-show_format','-of','json',str(recording_path)],text=True, creationflags=subprocess.CREATE_NO_WINDOW))
                video_streams = [s for s in media['streams'] if s['codec_type']=='video']
                audio_streams = [s for s in media['streams'] if s['codec_type']=='audio']
                check(video_streams and audio_streams and float(media['format']['duration']) > 2, 'Recorded file contains real video and audio')
                import array
                pcm = subprocess.check_output(['ffmpeg','-nostdin','-v','error','-i',str(recording_path),'-map','0:a:0','-ac','1','-ar','16000','-f','s16le','-'],timeout=30, creationflags=subprocess.CREATE_NO_WINDOW)
                values = array.array('h',pcm)
                report['recording_audio_peak'] = max((abs(v) for v in values), default=0)
                check(values and max(abs(v) for v in values)>0, 'Recorded microphone decodes to non-silent PCM')
                report['recording'].update(bytes=recording_path.stat().st_size, video_streams=len(video_streams), audio_streams=len(audio_streams), duration=float(media['format']['duration']), decoded_audio_peak=max(abs(v) for v in values))
                for index in range(2):
                    with socket.socket() as sock:
                        sock.bind(('127.0.0.1', 0))
                        stream_port = sock.getsockname()[1]
                    log = (out/f'rtmp-{index}.log').open('w')
                    receiver = subprocess.Popen(['ffmpeg','-nostdin','-y','-loglevel','warning','-listen','1','-i',f'rtmp://127.0.0.1:{stream_port}/live/phase6','-c','copy',str(out/f'loopback-{index}.flv')], stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
                    receivers.append((receiver, log))
                    before = {d['id'] for d in api('destinations')['targets']}
                    result = api('destination_save', dict(name=f'Phase 7 loopback {index}',server_url=f'rtmp://127.0.0.1:{stream_port}/live',stream_key='phase6',enabled=True))
                    targets.extend(d['id'] for d in result['targets'] if d['id'] not in before)
                # Never start user destinations: disable them temporarily, restoring below.
                existing = [d for d in boot['destinations']['targets'] if d.get('enabled')]
                for dest in existing:
                    api('destination_save', {**dest,'enabled':False})
                page.wait_for_timeout(700)
                api('destination_start')
                page.wait_for_timeout(4000)
                tool('obs_get_stats')
                page.wait_for_timeout(1100)
                stats = tool('obs_get_stats')
                report['loopback_streams'] = stats['outputs']
                check(sum(v.get('active', False) for k,v in stats['outputs'].items() if k.startswith('destination:')) == 2, 'Two real local RTMP outputs active')
                check(all(v['total_bytes'] > 0 and (v['bitrate_kbps'] or 0) > 0 for k,v in stats['outputs'].items() if k.startswith('destination:')), 'Both RTMP outputs carry bytes and measured bitrate')
                api('destination_stop')
                for target in targets:
                    api('destination_remove',dict(id=target))
                targets.clear()
                for dest in existing:
                    api('destination_save', dest)
                report['network_publication'] = 'Loopback only; no public broadcast'
                report['droidcam'] = {k: api('preview').get(k) for k in ['droidcam_loaded','droidcam_source_created','droidcam_reachable','droidcam_status']}
                # UI refresh includes newly created sources and exact microphone.
                page.reload(wait_until='domcontentloaded')
                wait('() => window.studio?.state?.preview?.has_non_black_frame')
                wait('() => studio.state.preview.source_levels_db.some(s=>s.available)')
                check(not report['errors'], f'Native browser errors: {report["errors"]}')
                check(not report.get('request_failures'), f'Native network errors: {report.get("request_failures")}')
                if os.environ.get('LOGICCUT_NATIVE_SCREENSHOTS') == '1':
                    import ctypes
                    from PIL import ImageGrab, ImageStat
                    user32=ctypes.windll.user32
                    user32.SetProcessDPIAware()
                    handles=[]
                    callback_type=ctypes.WINFUNCTYPE(ctypes.c_bool,ctypes.c_void_p,ctypes.c_void_p)
                    def visit(hwnd,unused):
                        process=ctypes.c_ulong()
                        user32.GetWindowThreadProcessId(hwnd,ctypes.byref(process))
                        if process.value==child.pid and user32.IsWindowVisible(hwnd):handles.append(hwnd)
                        return True
                    callback=callback_type(visit)
                    user32.EnumWindows(callback,0)
                    check(bool(handles),'Native desktop window found for unmodified full-desktop screenshots')
                    hwnd=ctypes.c_void_p(handles[0])
                    was_maximized=bool(user32.IsZoomed(hwnd))
                    page.locator('#windowMaximize').click()
                    page.wait_for_timeout(300)
                    check(bool(user32.IsZoomed(hwnd))!=was_maximized,'Custom maximize control changes the real native window')
                    page.locator('#windowMinimize').click()
                    page.wait_for_timeout(300)
                    check(bool(user32.IsIconic(hwnd)),'Custom minimize control minimizes the real native window')
                    user32.ShowWindow(hwnd,9)
                    if not user32.IsZoomed(hwnd):
                        page.locator('#windowMaximize').click()
                        page.wait_for_timeout(300)
                    user32.SetForegroundWindow(hwnd)
                    page.evaluate('studio.showRoom("inputs");studio.toggleAI(false)')
                    page.locator('.source-row').filter(has_text=camera['name']).locator('.source-name').click()
                    page.wait_for_timeout(1000)
                    captures=[]
                    def screenshot(name):
                        path=Path(r'C:/Users/bcw19/agent-tools')/name
                        picture=ImageGrab.grab(all_screens=True)
                        picture.save(path,format='PNG')
                        stats=ImageStat.Stat(picture.convert('RGB'))
                        check(path.stat().st_size>20000 and max(stats.stddev)>10,'True nonempty nonblack PNG '+name)
                        check(path.read_bytes().startswith(bytes([137,80,78,71,13,10,26,10])),'PNG signature '+name)
                        captures.append(dict(path=str(path),width=picture.width,height=picture.height,bytes=path.stat().st_size,sha256=hashlib.sha256(path.read_bytes()).hexdigest(),method='PIL ImageGrab full virtual desktop; no crop, resize or pixel edits'))
                    screenshot('logiccut-phase7-main.png')
                    page.evaluate('studio.showRoom("live");studio.toggleAI(true)')
                    tool('obs_set_studio_mode',dict(enabled=True))
                    tool('obs_set_preview_scene',dict(name='Phase 7 independent preview'))
                    wait('() => studio.state.preview?.scene_preview?.has_non_black_frame && !document.getElementById("scenePreviewImg").hidden')
                    page.evaluate('studio.sendChat("list scenes")')
                    page.wait_for_timeout(1200)
                    first=api('preview')
                    began=time.monotonic()
                    page.wait_for_timeout(2000)
                    last=api('preview')
                    elapsed=time.monotonic()-began
                    dual={key:(after['encoded_frames']-before['encoded_frames'])/elapsed for key,before,after in [('program',first,last),('preview',first['scene_preview'],last['scene_preview'])]}
                    report['dual_monitor_fps']=dual
                    report['dual_monitor_obs_stats']=tool('obs_get_stats')
                    check(all(fps>=20 for fps in dual.values()),'Independent Preview and Program both encode at least 20 fresh frames per second')
                    screenshot('logiccut-phase7-live.png')
                    report['screenshots']=captures
                ready.write_text(json.dumps(dict(pid=child.pid, port=port, checks=report['checks'], screenshot_ready=True)))
                report['screenshot_handoff'] = True
                if os.environ.get('LOGICCUT_NATIVE_AUTOCLOSE') == '1':
                    close.touch()
                deadline = time.monotonic()+900
                while not close.exists():
                    if child.poll() is not None or time.monotonic() > deadline:
                        raise AssertionError('Screenshot handoff ended before clean-close signal')
                    page.wait_for_timeout(500)
                if saved_settings:
                    api('settings', saved_settings)
                page.evaluate('setTimeout(()=>document.getElementById("windowClose").click(),100);true')
                child.wait(timeout=30)
                check(child.returncode == 0, 'Native process exited cleanly')
                report.update(passed=True, clean_shutdown=True)
                browser.close()
        except Exception as exc:
            report['failure'] = str(exc)
            try:
                report['preview_on_failure'] = api('preview')
            except Exception:
                pass
            raise
        finally:
            if child.poll() is None:
                try:
                    page.evaluate('setTimeout(()=>window.__TAURI_INTERNALS__.invoke("studio_window_close"),100);true')
                    child.wait(timeout=20)
                except Exception:
                    child.terminate()
                    child.wait(timeout=10)
            for receiver, log in receivers:
                if receiver.poll() is None:
                    receiver.terminate()
                    receiver.wait(timeout=10)
                log.close()
            if vault_snapshot is not None:
                vault.write_bytes(vault_snapshot)
            else:
                vault.unlink(missing_ok=True)
            report['exit_code'] = child.returncode
            (out/'verification.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
            print(json.dumps(report, indent=2))


if __name__ == '__main__':
    main()
