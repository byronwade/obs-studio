"""Phase 6 acceptance against the real Rust gateway in explicit mock-capture mode."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import subprocess
import time
import urllib.request
import urllib.parse
import hashlib
import shutil

import html5lib
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
SIZES = [(1280, 800), (1440, 900), (1920, 1080), (1024, 680)]


AUDIT = r"""() => {
 const visible=e=>{const r=e.getBoundingClientRect(),s=getComputedStyle(e);if(s.visibility==='hidden'||s.display==='none'||r.width<1||r.height<1||e.closest('[hidden]'))return false;let clip={left:0,top:0,right:innerWidth,bottom:innerHeight};for(let p=e.parentElement;p;p=p.parentElement){const s=getComputedStyle(p),b=p.getBoundingClientRect();if(/hidden|auto|scroll|clip/.test(s.overflow+s.overflowX+s.overflowY)){clip.left=Math.max(clip.left,b.left);clip.right=Math.min(clip.right,b.right);clip.top=Math.max(clip.top,b.top);clip.bottom=Math.min(clip.bottom,b.bottom);}}return Math.min(r.right,clip.right)>Math.max(r.left,clip.left)&&Math.min(r.bottom,clip.bottom)>Math.max(r.top,clip.top);};
 const small=[];let textCount=0;
 for(const e of document.querySelectorAll('body *'))if(visible(e)&&([...e.childNodes].some(n=>n.nodeType===3&&n.textContent.trim())||['INPUT','TEXTAREA','SELECT'].includes(e.tagName))){textCount++;if(parseFloat(getComputedStyle(e).fontSize)<12)small.push({id:e.id,tag:e.tagName,size:getComputedStyle(e).fontSize,text:e.textContent.slice(0,80)});}
 const ids=['titlebar','deck','stage','inspector','mixer'];const panels=ids.map(id=>document.getElementById(id)).filter(visible);const overlaps=[],outside=[];
 for(let i=0;i<panels.length;i++){const a=panels[i].getBoundingClientRect();if(a.left<-.5||a.top<-.5||a.right>innerWidth+.5||a.bottom>innerHeight+.5)outside.push(panels[i].id);for(let j=i+1;j<panels.length;j++){const b=panels[j].getBoundingClientRect();if(Math.min(a.right,b.right)-Math.max(a.left,b.left)>1&&Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top)>1)overlaps.push([panels[i].id,panels[j].id]);}}
 const overflow=[];for(const e of document.querySelectorAll('.titlebar,.toolbar,.dock-heading,.mixer-row,.source-row,.stage-heading,.inspector-tabs,.statusbar'))if(visible(e)&&e.scrollWidth>e.clientWidth+1)overflow.push({class:e.className,id:e.id,scroll:e.scrollWidth,width:e.clientWidth});
 return {textCount,small,overlaps,outside,overflow,documentOverflow:document.documentElement.scrollWidth>innerWidth};
}"""


def main():
    run = ROOT / 'target' / 'phase6-ui' / datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')
    run.mkdir(parents=True)
    report = dict(passed=False, checks=0, errors=[], layouts=[], scale={}, output=str(run))
    executable = Path(os.environ.get('LOGICCUT_VERIFY_EXE', ROOT / 'target/release/logiccut-studio.exe'))
    report['executable'] = dict(path=str(executable), bytes=executable.stat().st_size,
                              sha256=hashlib.sha256(executable.read_bytes()).hexdigest())
    parser = html5lib.HTMLParser(strict=False)
    parser.parse((ROOT / 'studio-ui/prototype.html').read_text('utf-8'))
    report['html_errors'] = [str(e) for e in parser.errors]
    metadata = ROOT / 'target/phase6-server.json'
    metadata.unlink(missing_ok=True)
    env = os.environ.copy()
    env['LOGICCUT_MOCK_OBS'] = '1'
    log = (run / 'server.log').open('w', encoding='utf-8')
    vault_path = ROOT / 'target/phase6-destinations.json'
    vault_snapshot = vault_path.read_bytes() if vault_path.exists() else None
    child = subprocess.Popen([str(executable), '--serve-ui'], cwd=ROOT, env=env, stdout=log, stderr=log)
    auth = None
    saved_settings = None
    browser = None
    local_http = urllib.request.build_opener(urllib.request.ProxyHandler({}))

    def check(condition, label):
        if not condition:
            raise AssertionError(label)
        report['checks'] += 1

    def api(op, args=None):
        req = urllib.request.Request(base + '/api', data=json.dumps(dict(op=op, args=args or {})).encode(),
                                     headers={'Content-Type': 'application/json', 'X-Studio-Token': auth}, method='POST')
        value = json.load(local_http.open(req, timeout=100))
        if not value['ok']:
            raise RuntimeError(value['error'])
        return value['result']

    try:
        deadline = time.monotonic() + 45
        while not metadata.exists() and child.poll() is None and time.monotonic() < deadline:
            time.sleep(.1)
        check(metadata.exists(), 'Rust control server did not start')
        data = json.loads(metadata.read_text())
        url = data['url']
        split = urllib.parse.urlsplit(url)
        base = urllib.parse.urlunsplit((split.scheme, split.netloc, '', '', ''))
        auth = urllib.parse.parse_qs(split.fragment)['token'][0]
        boot = api('bootstrap')
        check(boot['studio']['obs_mode'] != 'native', 'Scale verifier must use mock capture')
        check('access_token' not in json.dumps(boot) and 'refresh_token' not in json.dumps(boot), 'Credential leaked in bootstrap')
        report['subscription'] = {k: boot['subscription'][k] for k in ['connected', 'auth_mode', 'needs_refresh', 'models']}
        report['logiccut'] = boot['logiccut']
        # Start from defaults for reproducible geometry, restore operator settings afterward.
        saved_settings = boot['settings']
        settings = {**saved_settings, 'layout': dict(left=248, right=280, mixer=210, left_open=True, right_open=True)}
        settings.pop('ai', None)
        api('settings', settings)
        with sync_playwright() as p:
            browser = p.chromium.launch(channel='msedge', headless=True)
            context = browser.new_context(viewport=dict(width=1440, height=900))
            page = context.new_page()
            page.on('pageerror', lambda e: report['errors'].append(str(e)))
            page.on('console', lambda m: report['errors'].append(m.text) if m.type == 'error' else None)
            page.on('requestfailed', lambda r: report['errors'].append(r.failure + ' ' + r.url.split('#')[0]))
            page.on('response', lambda r: report['errors'].append(f'HTTP {r.status} {r.url}') if r.status >= 400 else None)
            # Studio continuously polls its gateway; a network-idle wait cannot settle.
            page.goto(url, wait_until='domcontentloaded')
            page.wait_for_function('window.studio && studio.state.studio')
            check(page.locator('#aiPanel').is_hidden(), 'AI starts closed')
            tokens = page.evaluate("() => Object.fromEntries(['--color-bg','--color-panel','--color-field','--color-fg','--color-marker'].map(k=>[k,getComputedStyle(document.documentElement).getPropertyValue(k).trim()]))")
            report['design_tokens'] = tokens
            def luminance(color):
                values = [int(color[i:i+2], 16) / 255 for i in (1, 3, 5)]
                return sum(weight * (v / 12.92 if v <= .04045 else ((v + .055) / 1.055)**2.4) for v, weight in zip(values, [.2126, .7152, .0722]))
            report['contrast'] = {k: round((luminance(tokens[k]) + .05) / (luminance(tokens['--color-panel']) + .05), 2) for k in ['--color-fg', '--color-marker']}
            check(all(v >= 4.5 for v in report['contrast'].values()), 'Primary and muted text contrast >= 4.5:1')
            check(page.evaluate("document.fonts.check('14px Inter') && document.fonts.check('12px \"Geist Mono\"')"), 'Local fonts decoded')
            check(page.locator('#titlebar').bounding_box()['y'] == 0, 'Frameless titlebar starts at window edge')
            for width, height in SIZES:
                page.set_viewport_size(dict(width=width, height=height))
                page.wait_for_timeout(250)
                for label, action in [('main', lambda: None), ('studio', lambda: page.locator('#studioMode').click()),
                                      ('stream', lambda: page.locator('[data-tab=streaming]').click()),
                                      ('logiccut', lambda: page.locator('[data-tab=logiccut]').click())]:
                    action()
                    page.wait_for_timeout(180)
                    audit = page.evaluate(AUDIT)
                    report['layouts'].append(dict(size=[width, height], view=label, **audit))
                    check(not any(audit[k] for k in ['small', 'overlaps', 'outside', 'overflow', 'documentOverflow']), f'Layout/readability {width}x{height} {label}: {audit}')
                page.locator('#studioMode').click()
                page.locator('[data-tab=properties]').click()
                page.screenshot(path=str(run / f'main-{width}x{height}.png'))
            page.set_viewport_size(dict(width=1440, height=900))
            page.locator('#aiToggle').click()
            check(page.locator('#aiPanel').is_visible(), 'AI toolbar toggle')
            check(page.locator('#aiModel option').count() == 4, 'Four requested models')
            page.locator('#aiModel').select_option('gpt-5.4')
            page.locator('#aiModel').select_option('gpt-6.1-sol')
            before = page.locator('#aiPanel').bounding_box()
            drag = page.locator('#aiDrag').bounding_box()
            page.mouse.move(drag['x'] + 90, drag['y'] + 22)
            page.mouse.down()
            page.mouse.move(drag['x'] - 90, drag['y'] + 65, steps=8)
            page.mouse.up()
            after = page.locator('#aiPanel').bounding_box()
            check(abs(before['x'] - after['x']) > 100, 'AI drag changes position')
            page.mouse.move(after['x'] + after['width'] - 3, after['y'] + after['height'] - 3)
            page.mouse.down()
            page.mouse.move(after['x'] + after['width'] + 65, after['y'] + after['height'] + 35, steps=8)
            page.mouse.up()
            page.wait_for_timeout(300)
            resized = page.locator('#aiPanel').bounding_box()
            check(resized['width'] > after['width'] + 30, 'AI resize changes width')
            page.locator('#chatExample').click()
            page.wait_for_selector('.tool-card[data-status=done]')
            check('obs_list_scenes' in page.locator('.tool-card').inner_text(), 'Rust tool-call card rendered')
            check(not page.evaluate(AUDIT)['small'], 'AI text is at least 12px')
            page.screenshot(path=str(run / 'ai-panel.png'))
            page.locator('#aiMinimize').click()
            check(page.locator('#chatForm').is_hidden(), 'AI minimize removes content')
            page.locator('#aiMinimize').click()
            page.locator('#aiOpacity').click()
            check(page.locator('#aiPanel').get_attribute('class').find('translucent') >= 0, 'AI opacity state applied')
            page.locator('#stage').focus()
            check(float(page.locator('#aiPanel').evaluate('e=>getComputedStyle(e).opacity')) < 1, 'AI opacity changes pixels outside focus')
            page.locator('#aiSnap').click()
            snapped = page.locator('#aiPanel').bounding_box()
            check(snapped['x'] == 16, 'AI snaps to requested corner')
            for width, height in SIZES:
                page.set_viewport_size(dict(width=width, height=height))
                page.wait_for_timeout(240)
                panel = page.locator('#aiPanel').bounding_box()
                check(panel['x'] >= 0 and panel['y'] >= 40 and panel['x']+panel['width'] <= width and panel['y']+panel['height'] <= height, f'AI bounds at {width}x{height}')
            page.set_viewport_size(dict(width=1440, height=900))
            page.keyboard.press('Escape')
            page.keyboard.press('Control+Shift+A')
            check(page.locator('#aiPanel').is_visible(), 'AI shortcut opens')
            page.keyboard.press('Control+/')
            check(page.locator('#aiPanel').is_hidden(), 'AI alternate shortcut closes')
            page.keyboard.press('Control+k')
            check(page.locator('#paletteBackdrop').is_visible(), 'Command palette shortcut')
            page.locator('#commandSearch').fill('lgctprc')
            check(page.locator('.command-row').count() > 0, 'Palette fuzzy search')
            page.keyboard.press('ArrowDown')
            page.keyboard.press('Enter')
            check(page.locator('#logiccutPanel').is_visible(), 'Palette executes command')
            page.locator('#stage').focus()
            page.keyboard.press('?')
            check(page.locator('#modalBackdrop').is_visible(), 'Shortcut cheat-sheet')
            page.keyboard.press('Escape')
            page.evaluate('studio.showTab("properties")')
            page.locator('#shortcutsSettings').click()
            page.locator('[data-shortcut=ai]').focus()
            page.keyboard.press('Alt+a')
            page.get_by_role('button', name='Save shortcuts', exact=True).click()
            page.wait_for_function('studio.state.settings.shortcuts.ai === "Alt+A"')
            page.locator('#stage').focus()
            page.keyboard.press('Alt+a')
            check(page.locator('#aiPanel').is_visible(), 'Custom shortcut takes effect')
            page.keyboard.press('Escape')
            check(api('settings')['shortcuts']['ai'] == 'Alt+A', 'Custom shortcut persisted in Rust')
            page.goto(url, wait_until='domcontentloaded')
            page.wait_for_function('window.studio && studio.state.studio')
            page.locator('#stage').focus()
            page.keyboard.press('Alt+a')
            check(page.locator('#aiPanel').is_visible(), 'Custom shortcut survives UI reload')
            check(api('settings').get('ai', {}).get('width', 0) >= 360, 'AI geometry persisted in Rust')
            page.keyboard.press('Escape')
            page.evaluate('studio.loadScale()')
            page.wait_for_function('document.getElementById("sourceList").dataset.total === "240"')
            check(page.locator('.source-row').count() < 30, 'Source virtualization bounded')
            check(page.locator('.mixer-row').count() < 20, 'Mixer virtualization bounded')
            report['scale']['serialized_window_bytes'] = len(json.dumps(api('scale_window', dict(limit=24))).encode())
            page.locator('#sourceList').evaluate('e=>e.scrollTop=e.scrollHeight')
            page.wait_for_timeout(150)
            check(page.locator('.source-row').count() < 30, 'Source DOM remains bounded at end of list')
            page.locator('#sourceList').evaluate('e=>e.scrollTop=0')
            start = time.monotonic()
            page.locator('#sourceSearch').fill('119')
            page.wait_for_function('document.getElementById("sourceList").dataset.total === "2"')
            report['scale']['filter_wall_ms'] = round((time.monotonic() - start) * 1000, 2)
            check(report['scale']['filter_wall_ms'] < 750, 'Scale search responds promptly')
            page.locator('#mixerSearch').fill('120')
            page.wait_for_function('document.getElementById("mixerList").dataset.total === "1"')
            page.locator('#muteAll').click()
            page.wait_for_timeout(200)
            check(api('scale_window', dict(kind='microphone', query='120'))['rows'][0]['muted'], 'Filtered bulk mute changes Rust state')
            page.locator('#soloAll').click()
            page.wait_for_timeout(200)
            check(api('scale_window', dict(kind='microphone', query='120'))['rows'][0]['solo'], 'Filtered bulk solo changes Rust state')
            page.locator('#bulkTrack').select_option('6')
            page.wait_for_timeout(200)
            check(api('scale_window', dict(kind='microphone', query='120'))['rows'][0]['tracks'] == [6], 'Bulk six-track routing')
            page.locator('#sourceSearch').fill('')
            page.locator('#mixerSearch').fill('')
            page.evaluate('studio.cameraPicker()')
            page.wait_for_selector('.camera-row')
            check(page.locator('.camera-row').count() < 24, 'Camera picker virtualization bounded')
            page.get_by_role('searchbox', name='Search cameras', exact=True).fill('119')
            page.wait_for_function('document.querySelector(".camera-window").dataset.total === "1"')
            check('119' in page.locator('.camera-row').inner_text(), 'Camera picker filter')
            page.keyboard.press('Escape')
            report['scale'].update(cameras=120, microphones=120, source_dom=page.locator('.source-row').count(), mic_dom=page.locator('.mixer-row').count())
            for width, height in SIZES:
                page.set_viewport_size(dict(width=width, height=height))
                page.wait_for_timeout(200)
                audit = page.evaluate(AUDIT)
                report['layouts'].append(dict(size=[width, height], view='scale', **audit))
                check(not any(audit[k] for k in ['small', 'overlaps', 'outside', 'overflow', 'documentOverflow']), f'Scale layout {width}x{height}: {audit}')
            page.evaluate('studio.showTab("streaming")')
            page.locator('#destinationName').fill('Phase 6 local test')
            page.locator('#destinationUrl').fill('rtmp://127.0.0.1:9/live')
            page.locator('#streamKey').fill('phase6-fixture-key')
            check(page.locator('#streamKey').get_attribute('type') == 'password', 'Stream key masked by default')
            page.locator('#showStreamKey').click()
            check(page.locator('#streamKey').get_attribute('type') == 'text', 'Explicit key reveal')
            page.get_by_role('button', name='Save destination', exact=True).click()
            page.wait_for_selector('.destination-row')
            check('phase6-fixture-key' not in ''.join(page.locator('.destination-row').all_text_contents()), 'Saved stream key never returned')
            target = next(d for d in api('destinations')['targets'] if d['name'] == 'Phase 6 local test')
            vault = (ROOT / 'target/phase6-destinations.json').read_text()
            check('phase6-fixture-key' not in vault, 'DPAPI vault has no plaintext fixture key')
            api('destination_save', {**target, 'name': 'Phase 6 edited destination', 'enabled': False})
            check(not next(d for d in api('destinations')['targets'] if d['id'] == target['id'])['enabled'], 'Destination edit and disable')
            api('destination_save', {**target, 'enabled': True})
            check(api('destination_test')[0]['test'].startswith('TCP reachability only'), 'Endpoint test is explicitly TCP only')
            api('destination_start')
            check(len(api('destinations')['active']) > 0, 'Rust mock multi-output start')
            api('destination_stop')
            api('destination_remove', dict(id=target['id']))
            narration = ROOT / 'target/phase6-narration.wav'
            if narration.exists():
                page.evaluate('studio.showTab("logiccut")')
                page.locator('#logiccutPreset').select_option('silence-trim')
                page.locator('#logiccutFile').fill(str(narration))
                page.locator('#saveMapping').click()
                page.locator('#runLogiccut').click()
                page.wait_for_selector('.job-row', timeout=30000)
                page.wait_for_function('document.querySelector(".job-row strong")?.textContent.endsWith(" · done")', timeout=45000)
                jobs = api('logiccut_jobs')
                report['logiccut_job_controls'] = dict(passed=True, jobs=len(jobs),statuses=[j['status'] for j in jobs.values()])
                check(all(j['status'] == 'done' for j in jobs.values()), 'Actual queued silence-trim job completes through UI')
            check(not report['errors'], f'Browser errors: {report["errors"]}')
            check(not report['html_errors'], f'HTML errors: {report["html_errors"]}')
            browser.close()
        api('settings', saved_settings)
        report['passed'] = True
    except Exception as exc:
        report['failure'] = str(exc)
        raise
    finally:
        if browser:
            try:
                browser.close()
            except Exception:
                pass
        if auth:
            if saved_settings:
                try:
                    api('settings', saved_settings)
                except Exception:
                    pass
            try:
                api('shutdown')
            except Exception:
                pass
        try:
            child.wait(timeout=20)
        except subprocess.TimeoutExpired:
            child.terminate()
            child.wait(timeout=10)
        log.close()
        if vault_snapshot is not None:
            vault_path.write_bytes(vault_snapshot)
        else:
            vault_path.unlink(missing_ok=True)
        report['server_exit_code'] = child.returncode
        (run / 'verification.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
        print(json.dumps(report, indent=2), flush=True)


if __name__ == '__main__':
    main()
