"""Phase 8 browser acceptance against the Rust gateway (explicit synthetic capture).

The 120+120 workload is synthetic and cannot be enabled on the native backend.
Operator settings and the DPAPI vault are restored even on a failing assertion.
"""
from datetime import datetime, timezone
import hashlib
import json
import os
import re
from pathlib import Path
import subprocess
import time
import urllib.parse
import urllib.request

import html5lib
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
SIZES = [(1024, 680), (1280, 800), (1440, 900), (1920, 1080)]
ROOMS = ['inputs', 'edit', 'live', 'color', 'audio', 'deliver']
AUDIT = r'''() => {
 const visible=e=>{if(!e)return false;const r=e.getBoundingClientRect(),s=getComputedStyle(e);if(s.visibility==='hidden'||s.display==='none'||r.width<1||r.height<1||e.closest('[hidden]'))return false;let clip={left:0,top:0,right:innerWidth,bottom:innerHeight};for(let p=e.parentElement;p;p=p.parentElement){const s=getComputedStyle(p),b=p.getBoundingClientRect();if(/hidden|auto|scroll|clip/.test(s.overflow+s.overflowX+s.overflowY)){clip.left=Math.max(clip.left,b.left);clip.right=Math.min(clip.right,b.right);clip.top=Math.max(clip.top,b.top);clip.bottom=Math.min(clip.bottom,b.bottom);}}return Math.min(r.right,clip.right)>Math.max(r.left,clip.left)&&Math.min(r.bottom,clip.bottom)>Math.max(r.top,clip.top);};
 const small=[];let textCount=0;
 for(const e of document.querySelectorAll('body *'))if(visible(e)&&([...e.childNodes].some(n=>n.nodeType===3&&n.textContent.trim())||['INPUT','TEXTAREA','SELECT'].includes(e.tagName))){textCount++;if(parseFloat(getComputedStyle(e).fontSize)<12)small.push({id:e.id,tag:e.tagName,size:getComputedStyle(e).fontSize});}
 const panels=['titlebar','deck','main','aiPanel'].map(id=>document.getElementById(id)).filter(visible),overlaps=[],outside=[];
 for(let i=0;i<panels.length;i++){const a=panels[i].getBoundingClientRect();if(a.left<-.5||a.top<-.5||a.right>innerWidth+.5||a.bottom>innerHeight+.5)outside.push(panels[i].id);for(let j=i+1;j<panels.length;j++){const b=panels[j].getBoundingClientRect();if(Math.min(a.right,b.right)-Math.max(a.left,b.left)>1&&Math.min(a.bottom,b.bottom)-Math.max(a.top,b.top)>1)overlaps.push([panels[i].id,panels[j].id]);}}
 const overflow=[];for(const e of document.querySelectorAll('.titlebar,.dock-heading,.mixer-row,.source-row,.stage-heading,.stage-foot,.inspector-tabs,.statusbar,.proposal-bar,.transition-row,.room-heading,.audio-master,.publish-row,.grade-controls,.export-controls'))if(visible(e)&&e.scrollWidth>e.clientWidth+1)overflow.push({class:e.className,id:e.id,scroll:e.scrollWidth,width:e.clientWidth});
 const view=document.querySelector('[data-view="'+studio.state.room+'"]');if(view.scrollHeight>view.clientHeight+2)overflow.push({id:'room-height',scroll:view.scrollHeight,height:view.clientHeight});
 return {textCount,small,overlaps,outside,overflow,documentOverflow:document.documentElement.scrollWidth>innerWidth};
}'''


def wait_for(page, expression, **kwargs):
    # Playwright's wait_for_function uses eval inside the page. Keep the real
    # production CSP enforced and poll through the debugger's evaluate instead.
    deadline=time.monotonic()+kwargs.get('timeout',30000)/1000
    while not page.evaluate(expression):
        assert time.monotonic()<deadline, 'Timed out: '+expression
        page.wait_for_timeout(50)


def main():
    run = ROOT/'target/phase8-ui'/datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')
    run.mkdir(parents=True)
    report = dict(passed=False, checks=0, errors=[], layouts=[], scale={}, output=str(run))
    exe = Path(os.environ.get('LOGICCUT_VERIFY_EXE', ROOT/'target/release/logiccut-studio.exe'))
    report['executable'] = dict(path=str(exe), bytes=exe.stat().st_size, sha256=hashlib.sha256(exe.read_bytes()).hexdigest())
    parser = html5lib.HTMLParser(strict=False)
    parser.parse((ROOT/'studio-ui/prototype.html').read_text('utf-8'))
    report['html_errors'] = [str(e) for e in parser.errors]
    meta = ROOT/'target/phase6-server.json';meta.unlink(missing_ok=True)
    env = dict(os.environ, LOGICCUT_MOCK_OBS='1')
    log = (Path(r'C:/Users/bcw19/agent-tools/phase8-20261221')/'ui-server.log').open('w', encoding='utf-8')
    vault = ROOT/'target/phase6-destinations.json';vault_snapshot = vault.read_bytes() if vault.exists() else None
    child = subprocess.Popen([str(exe), '--serve-ui'], cwd=ROOT, env=env, stdout=log, stderr=log, creationflags=subprocess.CREATE_NO_WINDOW)
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}));saved = None;auth = None;browser = None

    def check(condition, label):
        if not condition: raise AssertionError(label)
        report['checks'] += 1

    def api(op, args=None):
        req = urllib.request.Request(base+'/api', data=json.dumps(dict(op=op, args=args or {})).encode(), headers={'Content-Type':'application/json','X-Studio-Token':auth})
        v = json.load(http.open(req, timeout=110))
        if not v['ok']: raise RuntimeError(v['error'])
        return v['result']

    try:
        deadline=time.monotonic()+60
        while not meta.exists():
            assert child.poll() is None and time.monotonic()<deadline,'Rust server did not start'
            time.sleep(.05)
        url=json.loads(meta.read_text())['url'];parts=urllib.parse.urlsplit(url);auth=urllib.parse.parse_qs(parts.fragment)['token'][0];base=f'{parts.scheme}://{parts.netloc}'
        boot=api('bootstrap');saved=boot['settings']
        check(boot['studio']['obs_mode']!='native','Scale fixtures cannot touch physical capture devices')
        check('access_token' not in json.dumps(boot) and 'refresh_token' not in json.dumps(boot),'No credentials cross IPC')
        defaults={'shortcuts':{'palette':'Ctrl+K','ai':'Ctrl+Shift+A','ai_alt':'Ctrl+/','record':'Ctrl+Shift+R','stream':'Ctrl+Shift+S','mute':'Ctrl+M','studio':'Ctrl+Shift+T','transition':'Space','help':'?','left_drawer':'[','right_drawer':']','theme':'T',**{'room_'+r:str(i+1) for i,r in enumerate(ROOMS)}},'layout':{'left':250,'right':320,'mixer':200,'left_open':True,'right_open':False},'appearance':{'theme':'dark','room':'inputs'}}
        api('settings',defaults)
        with sync_playwright() as pw:
            browser=pw.chromium.launch(headless=True,channel='msedge');page=browser.new_page(viewport=dict(width=1440,height=900))
            page.on('pageerror',lambda e:report['errors'].append(str(e)))
            page.on('console',lambda m:report['errors'].append(m.text) if m.type=='error' else None)
            page.on('response',lambda r:report['errors'].append(f'HTTP {r.status} {r.url.split("?")[0]}') if r.status>=400 else None)
            page.on('requestfailed',lambda r:report['errors'].append('Network failure '+r.url.split('?')[0]))
            page.goto(url,wait_until='domcontentloaded');wait_for(page,'window.studio?.state?.studio')
            check(not report['html_errors'],'HTML parses without errors')
            check(page.locator('#rooms [data-room]').count()==6,'Six room tabs')
            check(page.evaluate('document.querySelectorAll("[id]").length===new Set([...document.querySelectorAll("[id]")].map(e=>e.id)).size'),'Unique element IDs')
            wait_for(page,"document.fonts.check('13px Inter') && document.fonts.check('12px \"Geist Mono\"')")
            check(page.evaluate('performance.getEntriesByType("resource").every(r=>r.name.startsWith(location.origin))'),'No external fonts, icons or network resources')
            page.locator('.source-row').first.click();selected=page.locator('.source-row strong').first.inner_text()
            check(page.locator('#ctxName').inner_text()==selected,'Selected source appears in Ask chip')
            page.keyboard.press('Control+k');check(page.locator('#commandSearch').evaluate('e=>e===document.activeElement'),'Ctrl+K focuses Ask bar')
            page.locator('#commandSearch').fill('lgctprc');check(page.locator('.command-row').count()>0,'Fuzzy command matching');page.keyboard.press('Enter');check(page.locator('[data-view=edit]').is_visible(),'Command executes room action')
            page.locator('#main').focus();page.keyboard.press('[');check(page.locator('#deck').is_hidden(),'Left drawer collapses');page.keyboard.press('[');check(page.locator('#deck').is_visible(),'Left drawer reopens')
            page.keyboard.press(']');check(page.locator('#aiPanel').is_visible(),'Agent drawer opens');page.locator('#main').focus();page.keyboard.press(']');check(page.locator('#aiPanel').is_hidden(),'Agent drawer closes')
            page.keyboard.press('t');check(page.locator('html').get_attribute('data-theme')=='light','Theme shortcut');page.wait_for_timeout(400);check(api('settings')['appearance']['theme']=='light','Theme persisted by Rust');page.keyboard.press('t')
            for i,room in enumerate(ROOMS):
                page.locator('#main').focus();page.keyboard.press(str(i+1));check(page.locator(f'[data-view={room}]').is_visible(),f'Room shortcut {i+1}')
            page.locator('#main').focus();page.keyboard.press('?');check(page.locator('#modalBackdrop').is_visible(),'Shortcut help');page.keyboard.press('Escape')
            page.evaluate('studio.showRoom("inputs")');page.locator('.source-row').first.click(button='right');check(page.locator('#contextPop').is_visible(),'Inline AI popover');check(page.locator('#popSugg button').count()>0,'Contextual suggestions');page.keyboard.press('Escape')
            box=page.locator('#videoWell').bounding_box();page.mouse.move(box['x']+box['width']*.2,box['y']+box['height']*.2);page.mouse.down();page.mouse.move(box['x']+box['width']*.7,box['y']+box['height']*.7,steps=5);page.mouse.up()
            check(page.locator('#contextPop').is_visible(),'Drag-on-picture prompt');check(page.evaluate('studio.state.context.region.width>0.4'),'Normalized region attached');page.keyboard.press('Escape')
            page.evaluate('studio.toggleAI(true)');page.locator('#chatPrompt').fill('list scenes');page.locator('#sendChat').click();page.wait_for_selector('.tool-card[data-status=done]');check('obs_list_scenes' in page.locator('.tool-card').first.inner_text(),'Structured live tool cards')
            wait_for(page,'!document.getElementById("sendChat").disabled')
            page.evaluate('(prompt)=>studio.sendChat(prompt)', '/obs_create_scene '+json.dumps(dict(name='Phase 8 UI scene')))
            wait_for(page,'studio.state.studio.scenes.some(s=>s.name==="Phase 8 UI scene")')
            check('Phase 8 UI scene' in page.locator('#sceneList').inner_text(),'AI tool mutations refresh the scene registry')
            status=api('subscription');check(('Ready' in page.locator('#subscriptionStatus').inner_text())==status['connected'],'Subscription badge reflects usable OAuth credentials');check('refresh needed' not in page.locator('#subscriptionStatus').inner_text(),'Expired ID token does not produce stale badge');page.evaluate('studio.toggleAI(false)')
            page.evaluate('studio.showRoom("edit")');page.locator('#logiccutFile').fill(str(ROOT/'target/phase6-narration.wav'));page.locator('#logiccutPreset').select_option('silence-trim');page.locator('#proposeEdit').click();wait_for(page,'studio.state.proposal?.status==="proposed"');check(page.locator('#propApply').is_disabled(),'Apply waits for review');page.locator('#propReview').click();page.wait_for_selector('#modalBackdrop:not([hidden])');check(page.locator('#modalTitle').inner_text()=='Review silence-trim','Proposal review shows real config');page.keyboard.press('Escape');check(page.locator('#propApply').is_enabled(),'Reviewed proposal can apply');page.locator('#propDismiss').click();wait_for(page,'studio.state.proposal.status==="dismissed"');check(page.locator('#propApply').is_disabled(),'Dismissed proposal cannot run')
            if (ROOT/'target/phase6-narration.wav').exists():
                page.locator('#proposeEdit').click();wait_for(page,'studio.state.proposal.status==="proposed"');page.locator('#propReview').click();page.wait_for_selector('#modalBackdrop:not([hidden])');page.keyboard.press('Escape');page.locator('#propApply').click();wait_for(page,'Object.values(studio.state.jobData).some(j=>j.status==="done")',timeout=90000);check(page.locator('.timeline-segment').count()>0,'Applied real silence edit populates timeline')
            page.evaluate('studio.showRoom("inputs");studio.loadScale()');wait_for(page,'document.getElementById("sourceList").dataset.total==="240"')
            check(page.locator('.source-row').count()<30,'240 source rows are virtualized');check(page.locator('.mixer-row').count()<20,'120 mic rows are virtualized');page.locator('#sourceList').evaluate('e=>e.scrollTop=e.scrollHeight');page.wait_for_timeout(200);check(page.locator('.source-row').count()<30,'Scrolled source DOM stays bounded');page.locator('#sourceList').evaluate('e=>e.scrollTop=0')
            start=time.monotonic();page.locator('#sourceSearch').fill('119');wait_for(page,'document.getElementById("sourceList").dataset.total==="2"');report['scale']['filter_ms']=round((time.monotonic()-start)*1000,2);check(report['scale']['filter_ms']<750,'240-channel filter remains responsive')
            page.locator('#mixerSearch').fill('120');wait_for(page,'document.getElementById("mixerList").dataset.total==="1"');page.locator('#muteAll').click();page.wait_for_timeout(250);check(api('scale_window',dict(kind='microphone',query='120'))['rows'][0]['muted'],'Bulk mute reaches Rust');page.locator('#soloAll').click();page.wait_for_timeout(250);check(api('scale_window',dict(kind='microphone',query='120'))['rows'][0]['solo'],'Bulk solo reaches Rust');page.locator('#bulkTrack').select_option('6');page.wait_for_timeout(250);check(api('scale_window',dict(kind='microphone',query='120'))['rows'][0]['tracks']==[6],'Six-track routing reaches Rust')
            report['scale'].update(cameras=120,microphones=120,serialized_window_bytes=len(json.dumps(api('scale_window',dict(limit=24))).encode()))
            page.locator('#sourceSearch').fill('');page.locator('#mixerSearch').fill('');page.evaluate('studio.cameraPicker()');page.wait_for_selector('.camera-row');check(page.locator('.camera-row').count()<24,'Camera picker is virtualized');page.get_by_role('searchbox',name='Search cameras',exact=True).fill('119');wait_for(page,'document.querySelector(".camera-window").dataset.total==="1"');check('119' in page.locator('.camera-row').inner_text(),'Camera picker filtering');page.keyboard.press('Escape')
            # Real gateway validation of encrypted destination state; no external broadcast.
            page.evaluate('studio.showRoom("deliver")');page.locator('#destinationName').fill('Phase 8 local fixture');page.locator('#destinationUrl').fill('rtmp://127.0.0.1:9/live');page.locator('#streamKey').fill('phase8-private-fixture');check(page.locator('#streamKey').get_attribute('type')=='password','Stream key masked');page.locator('#showStreamKey').click();check(page.locator('#streamKey').get_attribute('type')=='text','Explicit newly entered key reveal');page.get_by_role('button',name='Save destination',exact=True).click();page.wait_for_selector('.destination-row');check('phase8-private-fixture' not in page.locator('#destinations').inner_text(),'Saved keys stay masked');check('phase8-private-fixture' not in vault.read_text(),'DPAPI vault contains no plaintext key');target=next(d for d in api('destinations')['targets'] if d['name']=='Phase 8 local fixture');api('destination_remove',dict(id=target['id']))
            for theme in ['dark','light']:
                page.evaluate('(theme)=>{document.documentElement.dataset.theme=theme;studio.state.settings.appearance.theme=theme}',theme)
                colors=page.evaluate('() => [getComputedStyle(document.querySelector(".drawer")).backgroundColor,getComputedStyle(document.body).color,getComputedStyle(document.querySelector(".drawer .muted")).color]')
                def luminance(color):
                    rgb=[int(v)/255 for v in re.findall(r'\d+',color)[:3]]
                    rgb=[v/12.92 if v<=.04045 else ((v+.055)/1.055)**2.4 for v in rgb]
                    return .2126*rgb[0]+.7152*rgb[1]+.0722*rgb[2]
                background=luminance(colors[0])
                ratios=[(max(background,luminance(c))+.05)/(min(background,luminance(c))+.05) for c in colors[1:]]
                report.setdefault('contrast',{})[theme]=dict(primary=round(ratios[0],2),muted=round(ratios[1],2))
                check(min(ratios)>=4.5,theme+' text contrast meets 4.5:1')
                for width,height in SIZES:
                    page.set_viewport_size(dict(width=width,height=height))
                    for right in [False,True]:
                        page.evaluate('(right)=>studio.toggleAI(right)',right)
                        for room in ROOMS:
                            page.evaluate('(room)=>studio.showRoom(room)',room);page.locator('#main').focus();page.wait_for_timeout(100)
                            audit=page.evaluate(AUDIT);report['layouts'].append(dict(theme=theme,size=[width,height],room=room,agent=right,**audit));check(not any(audit[k] for k in ['small','overlaps','outside','overflow','documentOverflow']),f'{theme} {width}x{height} {room} agent={right}: {audit}')
            page.set_viewport_size(dict(width=1440,height=900));page.evaluate('studio.toggleAI(false);studio.showRoom("inputs")');page.screenshot(path=str(run/'inputs.png'));page.evaluate('studio.showRoom("live");studio.toggleAI(true)');page.screenshot(path=str(run/'live.png'))
            check(not report['errors'],f'Console/JS/network errors: {report["errors"]}')
            report['passed']=True;browser.close();browser=None
    except Exception as exc:
        report['failure']=str(exc)
        if browser:
            try: page.screenshot(path=str(run/'failure.png'))
            except Exception: pass
        raise
    finally:
        if browser:
            try: browser.close()
            except Exception: pass
        if auth:
            try:
                if saved: api('settings',saved)
                api('shutdown')
            except Exception: pass
        try:child.wait(timeout=25)
        except subprocess.TimeoutExpired:child.terminate();child.wait(timeout=10)
        log.close()
        if vault_snapshot is not None:vault.write_bytes(vault_snapshot)
        else:vault.unlink(missing_ok=True)
        report['server_exit_code']=child.returncode
        (run/'verification.json').write_text(json.dumps(report,indent=2),encoding='utf-8')
        (ROOT/'target/phase8-ui-latest.json').write_text(json.dumps(dict(path=str(run/'verification.json'),passed=report['passed'],checks=report['checks'],failure=report.get('failure')),indent=2))
        print(json.dumps({k:v for k,v in report.items() if k!='layouts'},indent=2),flush=True)

if __name__=='__main__':main()
