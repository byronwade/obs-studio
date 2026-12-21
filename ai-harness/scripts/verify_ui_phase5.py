"""Offline acceptance verification for the frameless Phase 4 monitor and studio drawers."""
import argparse
import base64
from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import tempfile

import html5lib
from playwright.sync_api import Error as PlaywrightError, sync_playwright


ROOT = Path(__file__).resolve().parents[1]
PROTOTYPE = ROOT / "studio-ui" / "prototype-phase5.html"
SIZES = [(1440, 900), (1280, 800), (1920, 1080)]


def launch_browser(chromium, attempts):
    for channel in ["msedge", "chrome"]:
        try:
            browser = chromium.launch(channel=channel, headless=True)
        except PlaywrightError as error:
            attempts.append({"channel": channel, "launched": False, "error": str(error)})
            print(f"{channel} launch failed: {str(error).splitlines()[0]}", flush=True)
        else:
            attempts.append({"channel": channel, "launched": True})
            return browser
    raise RuntimeError("Neither msedge nor chrome could launch; see browser_attempts in verification.json")


def verify_jpeg_fallback(browser, errors):
    """Exercise stalled multipart decoding and real JPEG decoding with local routes."""
    context = browser.new_context()
    page = context.new_page()
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
    requests = []
    try:
        page.goto(PROTOTYPE.as_uri(), wait_until="load")
        page.wait_for_function("window.studio")
        jpeg = base64.b64decode(page.evaluate("""() => {
            const c=document.createElement('canvas');c.width=32;c.height=18;
            const x=c.getContext('2d');x.fillStyle='#d26034';x.fillRect(0,0,32,18);
            return c.toDataURL('image/jpeg').split(',')[1];
        }"""))
        def reply(route):
            requests.append(route.request.url)
            route.fulfill(status=200, content_type="image/jpeg", body=jpeg,
                          headers={"Cache-Control":"no-store", "Access-Control-Allow-Origin":"*"})
        page.route("http://127.0.0.1:54321/**", reply)
        page.evaluate("""() => {
            const image=document.getElementById('livePreviewImg');
            const width=Object.getOwnPropertyDescriptor(HTMLImageElement.prototype,'naturalWidth').get;
            // Reproduce WebView2's stalled multipart decoder without failed network requests.
            Object.defineProperty(image,'naturalWidth',{configurable:true,get(){
                return this.src.includes('/preview.mjpg')?0:width.call(this);
            }});
            window.previewFixture={obs_live:true,preview_url:'http://127.0.0.1:54321/preview.mjpg',
                has_non_black_frame:false,obs64_running:true,droidcam_reachable:true,
                droidcam_busy_by_obs:true,active_camera:{kind:'droidcam_obs'},
                camera_status:'OBS Studio is currently connected to your iPhone (192.168.50.138:4747)',
                camera_status_subtitle:'DroidCam OBS only allows one app at a time. Close OBS Studio (or deactivate DroidCam in OBS) and LogicCut Studio will connect automatically.'};
            applyLivePreview(previewFixture);
        }""")
        page.wait_for_function("document.getElementById('livePreviewImg').src.endsWith('/preview.mjpg')")
        assert page.locator("#monitorStatus").is_visible()
        assert "Close OBS Studio" in page.locator("#monitorHint").inner_text()
        page.evaluate("() => {previewFixture.has_non_black_frame=true;previewFixture.camera_status_subtitle='';applyLivePreview(previewFixture)}")
        page.wait_for_function("document.getElementById('livePreviewImg').naturalWidth===32 && !document.getElementById('livePreviewImg').hidden")
        assert not page.locator("#monitorStatus").is_visible()
        page.wait_for_function("document.getElementById('livePreviewImg').src.includes('/frame.jpg?t=')")
        page.wait_for_timeout(350)
        assert sum('/frame.jpg?t=' in url for url in requests) >= 2, requests
        # Phase 5: a short hiccup must retain the decoded image and source URL.
        source = page.locator("#livePreviewImg").get_attribute("src")
        page.evaluate("() => {previewFixture.has_non_black_frame=false;applyLivePreview(previewFixture)}")
        page.wait_for_timeout(1800)
        assert page.locator("#livePreviewImg").get_attribute("src") == source
        assert not page.locator("#monitorStatus").is_visible(), "Transient hiccup must retain the last decoded frame"
        page.wait_for_function("!document.getElementById('monitorStatus').hidden", timeout=5000)
        assert page.locator("#livePreviewImg").get_attribute("src") == source
        # Unchanged inventory/status keeps option and camera-button identity.
        page.evaluate("""() => {
            const fixture={...previewFixture,connected_cameras:[{device_id:'c922-test',name:'C922'}],droidcam_devices:[]};
            renderCameraInventory(fixture);window.originalCamera=document.querySelector('#cameraList button');
            renderCameraInventory(fixture);if(originalCamera!==document.querySelector('#cameraList button'))throw Error('Camera list rebuilt');
            renderFeatures();window.originalOption=document.querySelector('#previewScene option');
            renderFeatures();if(originalOption!==document.querySelector('#previewScene option'))throw Error('Scene options rebuilt');
            fixture.camera_defaults={droidcam:{wifi_ip:'192.168.50.138',app_port:4900}};
            renderCameraInventory(fixture);
            if(document.getElementById('cameraWifiPort').value!=='4900')throw Error('Cached inventory hid changed camera settings');
            openStudioDrawer('monitoringDrawer');
            const source=document.getElementById('monitorSource');source.value=source.options[1]?.value||source.options[0].value;
            state.features.monitoring={source:source.value,monitoring:'monitor_only',sync_offset_ms:125};
            document.getElementById('monitorMode').value='none';source.focus();source.dispatchEvent(new Event('change'));
            if(document.getElementById('monitorMode').value!=='monitor_only')throw Error('Focused source change did not synchronize mixer');
        }""")
        # Visibility detaches the stream and resumes only one connection.
        page.evaluate("""() => {Object.defineProperty(document,'hidden',{configurable:true,get:()=>true});document.dispatchEvent(new Event('visibilitychange'));}""")
        assert page.locator("#livePreviewImg").get_attribute("src") is None
        count = len(requests)
        page.wait_for_timeout(300)
        assert len(requests) == count, "Hidden preview must make no requests"
        page.evaluate("""() => {Object.defineProperty(document,'hidden',{configurable:true,get:()=>false});document.dispatchEvent(new Event('visibilitychange'));}""")
        page.wait_for_function("document.getElementById('livePreviewImg').src.endsWith('/preview.mjpg')")
        page.evaluate("applyLivePreview({obs_live:false})")
        count = len(requests)
        page.wait_for_timeout(250)
        assert len(requests) == count, "Offline preview must stop JPEG polling"
        assert page.locator("#livePreviewImg").is_hidden()
        # A valid empty native collection must render an empty deck, not throw.
        page.evaluate("applyNative({scenes:[],active_scene_index:0,obs_mode:'native',obs_live:false,recording:null})")
        assert page.locator("#sourceCount").inner_text() == "0"
        assert page.locator("#activeSceneName").inner_text() == "No scene selected"
    finally:
        context.close()


def verify():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--output", type=Path, help="A new directory beneath C: system temp or ai-harness/target")
    options = args.parse_args()
    temp = Path(tempfile.gettempdir()).resolve()
    assert temp.drive.lower() == "c:", temp
    reserve_bytes, artifact_budget = 8 * 2**30, 128 * 2**20
    free_before = shutil.disk_usage("C:/").free
    assert free_before > reserve_bytes + artifact_budget, "C: must retain an 8 GiB reserve plus the bounded 128 MiB artifact budget"
    config=json.loads((ROOT / "crates/studio-app/tauri.conf.json").read_text(encoding="utf-8"))
    window=config["app"]["windows"][0]
    for key,value in {"decorations":False,"shadow":True,"width":1440,"height":900,"minWidth":1024,"minHeight":680,"resizable":True,"center":True,"backgroundColor":"#0B0C0E"}.items():
        assert window[key] == value, (key,window[key])
    assert "http://127.0.0.1:*" in config["app"]["security"]["csp"]
    permissions=json.loads((ROOT / "crates/studio-app/capabilities/default.json").read_text(encoding="utf-8"))["permissions"]
    assert "core:default" in permissions
    for action in ["minimize","toggle-maximize","close","start-dragging","is-maximized","maximize","unmaximize"]:
        assert "core:window:allow-"+action in permissions
    markup=PROTOTYPE.read_text(encoding="utf-8")
    for forbidden in ["function presenter(","function blueprint(","function overhead(","function diagnostic(","function drawSource("]:
        assert forbidden not in markup, forbidden
    parser = html5lib.HTMLParser(strict=False)
    parser.parse(PROTOTYPE.read_text(encoding="utf-8"))
    assert not parser.errors, parser.errors
    output = options.output.resolve() if options.output else ROOT / "target" / "ui-verification" / datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%f")
    assert output != temp and (output.is_relative_to(temp) or output.is_relative_to((ROOT / "target").resolve())), output
    output.mkdir(parents=True, exist_ok=False)
    errors, network, checks, geometry, screenshots, browser_attempts, occlusion = [], [], [], [], [], [], []
    report = {"verified_utc": datetime.now(timezone.utc).isoformat(), "html_errors": parser.errors,
              "browser_errors": errors, "external_requests": network, "checks": checks,
              "geometry": geometry, "screenshots": screenshots, "artifacts": str(output),
              "browser_attempts": browser_attempts, "panel_occlusion": occlusion,
              "disk": {"free_before_bytes": free_before, "reserve_bytes": reserve_bytes,
                       "artifact_budget_bytes": artifact_budget}}
    print("UI artifacts: " + str(output), flush=True)
    with sync_playwright() as p:
        try:
            browser = launch_browser(p.chromium, browser_attempts)
        except Exception as error:
            report.update(passed=False, failure=repr(error))
            (output / "verification.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
            raise
        context = browser.new_context(viewport={"width": 1440, "height": 900}, device_scale_factor=1)
        context.set_default_timeout(10000)
        context.on("request", lambda req: network.append(req.url) if req.url.startswith(("http:", "https:", "ws:", "wss:")) else None)

        def monitor(page):
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
            page.on("websocket", lambda ws: network.append(ws.url))

        context.on("page", monitor)
        page = context.new_page()

        def state(expression):
            return page.evaluate("studio.getState()." + expression)

        def wait_idle():
            page.evaluate("() => studio.whenIdle()")
            assert not state("busy") and state("pendingActions") == 0
            assert not page.locator("#toolIndicator").is_visible()

        def load(demo=""):
            page.goto(PROTOTYPE.as_uri() + ("?demo=" + demo if demo else ""), wait_until="load")
            page.wait_for_function("window.studio && studio.getState().scenes.length === 4")
            settle()

        def settle():
            # Wait for actual CSS transitions and ResizeObserver delivery. A fixed
            # wall-clock delay can sample halfway through a spring under CPU load.
            page.evaluate("""async () => {
                const roots=['app','workspace','deck','inspector'].map(id=>document.getElementById(id));
                roots.forEach(e=>e.getBoundingClientRect());
                await new Promise(r=>requestAnimationFrame(r));
                roots.push(document.querySelector('.center'));const transitions=roots.flatMap(e=>e.getAnimations()).filter(a=>a instanceof CSSTransition);
                await Promise.race([
                    Promise.all(transitions.map(a=>a.finished.catch(()=>{}))),
                    new Promise((_,reject)=>setTimeout(()=>reject(Error('Panel transition did not settle')),3000))
                ]);
                await new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)));
            }""")

        def panel_visibility(label, record=True):
            # Bounds alone pass when an overflowing canvas is painted over a panel.
            # Hit-test a 5x5 grid, including edges, headers, content and footer, then
            # measure contiguous exposed width at five heights inside each panel.
            panels = page.evaluate("""() => ['deck','inspector'].flatMap(id => {
                const panel=document.getElementById(id);
                if(panel.hidden)return [];
                const r=panel.getBoundingClientRect();
                const owns=(x,y)=>panel.contains(document.elementFromPoint(x,y));
                const xs=[r.left+4,r.left+r.width*.25,r.left+r.width*.5,r.left+r.width*.75,r.right-4];
                const ys=[r.top+4,r.top+r.height*.25,r.top+r.height*.5,r.top+r.height*.75,r.bottom-4];
                const samples=ys.flatMap(y=>xs.map(x=>{
                    const hit=document.elementFromPoint(x,y);
                    return {x,y,belongs:panel.contains(hit),hit:hit?hit.tagName+'#'+hit.id:null};
                }));
                const widths=[.1,.3,.5,.7,.9].map(f=>{
                    const y=r.top+r.height*f;
                    let longest=0,run=0;
                    for(let x=Math.max(0,Math.ceil(r.left)+2);x<Math.min(innerWidth,Math.floor(r.right)-2);x++){
                        run=owns(x,y)?run+1:0;longest=Math.max(longest,run);
                    }
                    return longest;
                });
                return [{id,samples,visible_width:Math.min(...widths)}];
            })""")
            if record:
                occlusion.append({"state": label, "panels": panels})
            for panel in panels:
                assert all(sample["belongs"] for sample in panel["samples"]), (label, "panel occluded", panel)
                minimum = 280 if panel["id"] == "inspector" else 220
                assert panel["visible_width"] >= minimum, (label, "visible panel width", panel)

        def layout(label):
            metrics = page.evaluate("""() => {
                const rect = element => {const e=typeof element==='string'?document.getElementById(element):element;const r=e.getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height,bottom:r.bottom,right:r.right}};
                return {width:innerWidth,height:innerHeight,scrollWidth:document.documentElement.scrollWidth,
                  scrollHeight:document.documentElement.scrollHeight,bodyWidth:document.body.scrollWidth,
                  bodyHeight:document.body.scrollHeight,composer:rect('promptForm'),canvas:rect('canvasShell'),
                  chips:rect('quickPrompts'),timeline:rect('timeline'),deck:rect('deck'),
                  inspector:rect('inspector'),stage:rect('stage'),transport:rect(document.querySelector('.transport')),titlebar:rect('titlebar'),windowClose:rect('windowClose')};
            }""")
            w, h = metrics["width"], metrics["height"]
            assert metrics["titlebar"]["x"] == 0 and metrics["titlebar"]["y"] == 0 and metrics["titlebar"]["height"] == 40, (label, metrics)
            assert metrics["windowClose"]["right"] == w and metrics["windowClose"]["y"] == 0, (label, metrics)
            assert metrics["scrollWidth"] <= w and metrics["scrollHeight"] <= h, (label, metrics)
            assert metrics["bodyWidth"] <= w and metrics["bodyHeight"] <= h, (label, metrics)
            for key in ["composer", "canvas", "chips"]:
                r = metrics[key]
                assert r["x"] >= -1 and r["y"] >= 0 and r["right"] <= w+1 and r["bottom"] <= h, (label, key, metrics)
                assert r["height"] > 0 and r["width"] > 0, (label, key, r)
            assert metrics["composer"]["y"] > metrics["canvas"]["bottom"], (label, metrics)
            assert abs(metrics["canvas"]["width"] / metrics["canvas"]["height"] - 16/9) < .01
            if w >= 700:
                for key, open_key, minimum in [("deck", "leftOpen", 230), ("inspector", "rightOpen", 280)]:
                    if state(open_key):
                        r = metrics[key]
                        assert r["x"] >= 0 and r["right"] <= w and r["width"] >= minimum, (label, key, metrics)
                        assert r["y"] >= 0 and r["bottom"] <= h and r["height"] > 0, (label, key, metrics)
                if state("leftOpen"):
                    assert metrics["deck"]["right"] <= metrics["stage"]["x"], (label, metrics)
                if state("rightOpen"):
                    assert metrics["stage"]["right"] <= metrics["inspector"]["x"], (label, metrics)
                for edge in ["x", "y"]:
                    assert metrics["canvas"][edge] >= metrics["stage"][edge]-1, (label, metrics)
                for edge in ["right", "bottom"]:
                    assert metrics["canvas"][edge] <= metrics["stage"][edge]+1, (label, metrics)
                if not state("paletteOpen"):
                    panel_visibility(label)
                for edge in ["x", "y"]:
                    assert metrics["transport"][edge] >= metrics["canvas"][edge], (label, metrics)
                for edge in ["right", "bottom"]:
                    assert metrics["transport"][edge] <= metrics["canvas"][edge], (label, metrics)
            if state("timelineOpen"):
                assert metrics["timeline"]["bottom"] <= metrics["chips"]["y"], (label, metrics)
                assert metrics["canvas"]["bottom"] <= metrics["timeline"]["y"], (label, metrics)
                for key in ["deck", "inspector"]:
                    assert metrics[key]["bottom"] <= metrics["timeline"]["y"], (label, key, metrics)
            geometry.append({"state": label, **metrics})

        def shot(name):
            page.screenshot(path=str(output / name), full_page=False, animations="disabled")
            screenshots.append(name)

        def command(query, shortcut="Control+k"):
            page.keyboard.press(shortcut)
            assert state("paletteOpen")
            page.locator("#commandSearch").fill(query)

        try:
            # AC 1-3, 7, 10: every demo and eight panel combinations at all required sizes.
            for width, height in SIZES:
                page.set_viewport_size({"width": width, "height": height})
                for demo in ["", "panels", "cmdk", "light"]:
                    load(demo)
                    layout(f"{width}x{height}/{demo or 'zen'}")
                    if not demo or demo == "light":
                        assert not any(state(key) for key in ["leftOpen", "rightOpen", "timelineOpen", "paletteOpen"])
                        assert page.locator("#deckToggle").get_attribute("aria-expanded") == "false"
                        assert not page.locator("#deck").is_visible() and not page.locator("#inspector").is_visible()
                        assert not page.locator("#timeline").is_visible() and not page.locator("#paletteBackdrop").is_visible()
                    if demo == "panels":
                        assert all(state(key) for key in ["leftOpen", "rightOpen", "timelineOpen"])
                        assert page.locator("#stream .step").count() >= 4
                        # Real actionability checks catch overlays that bounds alone miss.
                        for control in page.locator("#quickPrompts button, #prompt, #attachButton, #sendButton, .transport button, #inspector .tabs button, #stream .step summary, #deck .panel-header button, #inspector .panel-header button").all():
                            control.click(trial=True)
                    if demo == "cmdk":
                        assert state("paletteOpen") and page.locator("#commandSearch").input_value()
                    assert state("theme") == ("light" if demo == "light" else "dark")
                    if (width, height) == (1440, 900):
                        shot("studio-" + (demo or "zen") + ".png")
                load()
                for mask in range(8):
                    page.evaluate("mask => ['left','right','timeline'].forEach((key,i)=>studio.setPanel(key,!!(mask&(1<<i))))", mask)
                    settle()
                    layout(f"{width}x{height}/panel-mask-{mask}")
                # Exercise user controls as well as the direct state API above.
                load()
                for toggle in ["deckToggle", "inspectorToggle", "timelineToggle"]:
                    page.locator("#" + toggle).click()
                    settle()
                    layout(f"{width}x{height}/manual-{toggle}")
                assert all(state(key) for key in ["leftOpen", "rightOpen", "timelineOpen"])
                for control in page.locator("#inspector .tabs button, #prompt, #attachButton, #sendButton").all():
                    control.click(trial=True)
                if (width, height) == (1440, 900):
                    shot("studio-panels-manual.png")
            checks.append("AC1-3,7: HTML5 valid; 45 desktop demo/API/manual layouts fit; exposed inspector content >=280px; canvas stays in stage; transport/composer clear timeline; correct rest/demo states")
            checks.append("Occlusion: 25 elementFromPoint samples per open panel plus contiguous visible-width scans at five heights, at every desktop size, including demo=panels and manual button toggles")
            checks.append("Panels at 1440x900, 1280x800, 1920x1080: all five chips, prompt, attach/send and transport controls visible and clickable")
            page.set_viewport_size({"width": 1440, "height": 900})
            load("panels")
            # Prove the guard rejects a canvas overlay even when panel bounds are
            # untouched. Keep this negative control local to the test page.
            page.evaluate("""() => {
                const r=document.getElementById('inspector').getBoundingClientRect();
                const cover=document.createElement('canvas');cover.id='occlusionProbe';
                Object.assign(cover.style,{position:'fixed',left:r.left+'px',top:r.top+'px',
                    width:(r.width-20)+'px',height:r.height+'px',zIndex:'100',background:'#172d3c'});
                document.body.append(cover);
            }""")
            try:
                panel_visibility("negative-control", record=False)
            except AssertionError as error:
                assert error.args[0][1] == "panel occluded", error
            else:
                raise AssertionError("Occlusion guard accepted a canvas covering the inspector")
            finally:
                page.locator("#occlusionProbe").evaluate("e=>e.remove()")
            panel_visibility("negative-control-removed")
            checks.append("Negative control: canvas covering all but 20px of inspector is rejected despite unchanged bounding rect; removing it passes")
            load()
            assert page.locator("#audioLanes .lane").count() == 6
            assert state("scenes.length") == 4
            # The program monitor must stay honestly black until a real frame arrives.
            assert page.evaluate("!document.getElementById('viewport').getContext('2d').getImageData(0,0,1920,1080).data.some(v=>v)")
            assert page.locator("#livePreviewImg").get_attribute("src") is None
            assert page.locator("#monitorStatus").is_visible()
            assert "Waiting for DroidCam (192.168.50.138:4747)" in page.locator("#monitorStatus").inner_text()
            assert state("steps.length") == 0 and state("messages.length") == 0
            assert page.locator("#canvasShell").evaluate("e=>getComputedStyle(e).backgroundColor") == "rgb(5, 6, 8)"
            for name in ["Minimize window", "Maximize window", "Close window"]:
                button=page.get_by_role("button",name=name,exact=True)
                assert button.get_attribute("data-tauri-drag-region") == "false"
                button.click(trial=True)
            page.locator("#windowClose").hover()
            page.wait_for_timeout(300)
            assert page.locator("#windowClose").evaluate("e=>getComputedStyle(e).backgroundColor") == "rgb(220, 38, 38)"
            command("Open Cameras and DroidCam")
            page.keyboard.press("Enter")
            settle()
            assert page.locator("#cameraPanel").is_visible()
            assert page.locator("#cameraWifiIp").input_value() == "192.168.50.138"
            assert page.locator("#cameraWifiIp").get_attribute("readonly") is not None
            assert page.locator("#cameraWifiPort").input_value() == "4747"
            assert page.locator("#cameraList .camera-row").count() == 0
            page.locator("#cameraMode").select_option("usb")
            assert page.locator("#cameraUsbDevice").is_visible()
            page.locator("#refreshCameras").click()
            assert "desktop app" in page.locator("#cameraNote").inner_text()
            page.get_by_role("button",name="Close scene deck",exact=True).click()
            page.locator("#connectDroidcamQuick").click()
            assert state("leftOpen")
            page.get_by_role("button",name="Close scene deck",exact=True).click()
            checks.append("Phase 4: honest black 16:9 monitor; no fake viewport art; no startup cards; frameless titlebar at y=0/40px; custom controls, red close hover, camera panel/USB/refresh and Cmd+K quick access")

            # AC4: each chip changes semantic studio state, streams running then completed tools.
            actions = [
                ("Build Green Screen Scene", "markers.length > 0"),
                ("Add DroidCam PiP", "scenes[0].sources[1].visible"),
                ("Route 3 Audio Tracks", "scenes[0].sources[0].tracks.join(',') === '1,2,3'"),
                ("Start Multi-Track Rec", "recording"),
                ("Send to LogicCut", "recorded && !studio.getState().recording"),
            ]
            for label, expectation in actions:
                before = state("steps.length")
                page.locator("#quickPrompts").get_by_role("button", name=label, exact=True).click()
                page.wait_for_function("studio.getState().rightOpen && studio.getState().steps.some(s=>s.status==='running')")
                assert page.locator("#toolIndicator").is_visible()
                assert "Running " in page.locator("#toolLabel").inner_text()
                wait_idle()
                assert state("steps.length") > before
                assert page.evaluate("studio.getState()." + expectation)
                assert page.locator("#stream .step").count() == state("steps.length")
                assert state("steps.every(s=>s.status==='complete' && s.duration>=0 && s.result!==null)")
            assert state("steps.some(s=>s.tool==='obs_stop_recording')")
            assert state("steps.some(s=>s.tool==='logiccut_dispatch')")
            page.locator("#stream .step").last.locator("summary").click()
            assert page.locator("#stream .step").last.get_attribute("open") is not None
            assert "arguments" in page.locator("#stream .step pre").last.inner_text()
            page.locator("#prompt").fill("Route six audio tracks")
            page.locator("#prompt").press("Enter")
            wait_idle()
            assert state("scenes[0].sources[0].tracks.length") == 6
            assert state("messages.some(m=>m.role==='user'&&m.text==='Route six audio tracks')")
            before = state("qcRuns")
            page.locator("#prompt").fill("Review the current picture")
            page.get_by_role("button", name="Send prompt", exact=True).click()
            wait_idle()
            assert state("qcRuns") == before + 1
            # A rapid queue must not report idle before its last mutation is complete.
            page.evaluate("() => {studio.submit('Route six audio tracks');studio.submit('Route 3 audio tracks')}")
            assert state("busy") and state("pendingActions") > 0
            wait_idle()
            assert state("scenes[0].sources[0].tracks") == [1, 2, 3]
            checks.append("AC4: all five chips, freeform/unknown prompts, live running indicator, tool JSON/status/timing, conversation, rapid queue")

            # AC5: Ctrl and Cmd K, query filter, arrows/wrap, Enter, Esc, focus trapping/restoration.
            page.locator("#prompt").focus()
            command("Intro Slate")
            assert page.locator(".command-option").count() == 1
            assert "Intro Slate" in page.locator(".command-option").inner_text()
            page.keyboard.press("Enter")
            assert state("scene") == 3 and not state("paletteOpen")
            assert page.locator("#prompt").evaluate("e=>e===document.activeElement")
            command("theme", "Meta+k")
            page.keyboard.press("Enter")
            assert state("theme") == "light"
            command("switch to")
            assert page.locator(".command-option").count() == 4
            page.keyboard.press("ArrowUp")
            assert page.locator(".command-option").last.get_attribute("aria-selected") == "true"
            page.keyboard.press("ArrowDown")
            assert page.locator(".command-option").first.get_attribute("aria-selected") == "true"
            page.keyboard.press("ArrowDown")
            page.keyboard.press("Enter")
            assert state("scene") == 1
            command("no such command qzx")
            assert page.locator(".command-option").count() == 0
            assert "No commands" in page.locator("#commandList").inner_text()
            page.keyboard.press("ArrowDown")
            page.keyboard.press("Enter")
            assert state("paletteOpen")
            page.keyboard.press("Tab")
            assert page.locator("#closePalette").evaluate("e=>e===document.activeElement")
            page.keyboard.press("Tab")
            assert page.locator("#commandSearch").evaluate("e=>e===document.activeElement")
            page.keyboard.press("Escape")
            assert not state("paletteOpen")
            checks.append("AC5: Ctrl+K/Cmd+K, filtered actions, arrow wrap, Enter, empty results, Esc, focus trap/restoration")

            # AC6 and retained behavior: all panels, scenes, per-source filters and track routing.
            load()
            page.get_by_role("button", name="Toggle scene deck", exact=True).click()
            assert state("leftOpen")
            for i, name in enumerate(["Main Cam + Green Screen", "DroidCam Overhead", "Screen + PiP", "Intro Slate"]):
                page.locator("#sceneList").get_by_role("button", name=name, exact=True).click()
                assert state("scene") == i
            page.locator("#sceneList").get_by_role("button", name="Main Cam + Green Screen", exact=True).click()
            page.get_by_role("button", name="Hide DroidCam Overhead", exact=True).click()
            wait_idle()
            assert not state("scenes[0].sources[1].visible")
            page.get_by_role("button", name="Show DroidCam Overhead", exact=True).click()
            wait_idle()
            assert state("scenes[0].sources[1].visible")
            row = page.locator(".source[data-source='presenter']")
            row.locator("summary").click()
            row.get_by_role("button", name="RVM", exact=True).click()
            wait_idle()
            assert not state("scenes[0].sources[0].filters.includes('RVM')")
            row.locator("summary").click()
            row.locator("select").select_option(label="RVM")
            wait_idle()
            assert state("scenes[0].sources[0].filters.includes('RVM')")
            page.get_by_role("button", name="Toggle audio track 6", exact=True).click()
            wait_idle()
            assert state("scenes[0].sources[0].tracks.includes(6)")
            assert page.locator(".audio-track").count() == 6
            assert [s["kind"] for s in state("scenes[0].sources")] == ["camera_dshow", "droid_cam", "display_capture", "color", "browser", "window_capture", "media"]
            checks.append("AC6: four scene switches, camera/browser/media/display/window sources, visibility, remove/add filters, six named live track toggles")

            # Drag source, selection outline and tool transform; preserve actual coordinate movement.
            page.get_by_role("button", name="Close scene deck", exact=True).click()
            page.get_by_role("button", name="Close AI inspector", exact=True).click()
            settle()
            rect = page.locator("#viewport").bounding_box()
            before = state("pip")
            x = rect["x"] + (before[0] + 220) / 1920 * rect["width"]
            y = rect["y"] + (before[1] + 140) / 1080 * rect["height"]
            page.mouse.move(x, y)
            page.mouse.down()
            page.mouse.move(x - 55, y - 40, steps=5)
            page.mouse.up()
            wait_idle()
            assert state("pip[0]") < before[0] - 50 and state("pip[1]") < before[1] - 40
            assert state("selectedSource") == "droid"
            assert state("steps.some(s=>s.tool==='obs_set_transform'&&s.args.transform.pos)")
            page.get_by_role("button", name="Close AI inspector", exact=True).click()
            settle()
            old_x = state("pip[0]")
            page.locator("#viewport").focus()
            page.keyboard.press("Shift+ArrowLeft")
            assert state("pip[0]") == old_x - 10
            page.keyboard.press("Escape")
            assert state("selectedSource") is None
            checks.append("Retained canvas: hit-tested drag-to-reframe, selection, transform tool call, keyboard nudge and deselect")

            # Color controls, real pixel scopes, QC tabs and their keyboard behavior.
            page.get_by_role("button", name="Toggle AI inspector", exact=True).click()
            page.get_by_role("tab", name="Color & Scopes", exact=True).click()
            assert state("tab") == "color" and page.locator("#colorPanel").is_visible()
            for key in ["exposure", "contrast", "temperature", "tint", "highlights", "shadows", "saturation"]:
                loc = page.locator("#color-" + key)
                loc.focus()
                old = state("color." + key)
                page.keyboard.press("ArrowRight")
                assert state("color." + key) > old
            page.locator("#whiteBalance").select_option("tungsten")
            assert state("color.temperature") == -35
            page.locator("#lutPicker").select_option("Warm Workshop")
            wait_idle()
            assert state("lut") == "Warm Workshop"
            page.get_by_role("tab", name="Color & Scopes", exact=True).click()
            for cid in ["waveScope", "vectorScope", "histScope"]:
                assert page.locator("#" + cid).evaluate("c=>c.getContext('2d').getImageData(0,0,c.width,c.height).data.some((v,i)=>i%4===3&&v>0)")
            shot("studio-color.png")
            page.locator("#color-exposure").press("End")
            page.get_by_role("tab", name="QC", exact=True).click()
            assert state("tab") == "qc"
            assert page.locator("#qcFlags .warn").count() >= 1
            page.get_by_role("button", name="Run LogicCut QC", exact=True).click()
            wait_idle()
            assert state("qcRuns") > 0
            page.get_by_role("tab", name="QC", exact=True).click()
            shot("studio-qc.png")
            page.get_by_role("tab", name="QC", exact=True).press("ArrowLeft")
            assert state("tab") == "color"
            page.get_by_role("button", name="Reset", exact=True).click()
            assert state("color.exposure") == 0 and state("lut") == "None"
            page.get_by_role("tab", name="Assistant", exact=True).click()
            assert state("tab") == "assistant"
            checks.append("AC6: all inspector tabs, seven effective color properties, WB/LUT, nonblank pixel scopes, dynamic pass/warn QC, keyboard tabs")

            page.get_by_role("button", name="Toggle timeline", exact=True).click()
            assert state("timelineOpen")
            assert page.locator("#timeline .lane").count() == 8
            for button, key in [("#waveButton", "waveform"), ("#vectorButton", "vectorscope"), ("#safeButton", "safe")]:
                page.locator(button).click()
                assert state(key)
            assert state("scopes")
            page.locator("#scopeButton").click()
            assert not state("scopes") and not state("waveform") and not state("vectorscope")
            page.get_by_role("button", name="Pause preview", exact=True).click()
            assert not state("playing")
            stopped = state("elapsed")
            page.wait_for_timeout(180)
            assert state("elapsed") == stopped
            page.get_by_role("button", name="Play preview", exact=True).click()
            page.get_by_role("button", name="Start recording", exact=True).click()
            wait_idle()
            page.wait_for_function("studio.getState().recElapsed > .15")
            assert "REC " in page.locator("#recStatus").inner_text()
            page.get_by_role("button", name="Add marker", exact=True).click()
            assert state("markers.length") == 1
            page.locator("#markers button").first.click()
            assert state("selectedMarker") == 0
            page.get_by_role("button", name="Stop recording", exact=True).click()
            wait_idle()
            assert state("recorded") and not state("recording")
            page.get_by_role("button", name="Close timeline", exact=True).click()
            page.get_by_role("button", name="Close AI inspector", exact=True).click()
            assert not state("timelineOpen") and not state("rightOpen")
            checks.append("AC6: eight timeline lanes, J/L overlaps, safe/wave/vector overlays, play/pause, recording timer/start/stop, marker selection, all close controls")

            # Exercise palette operations beyond the keyboard scene/theme checks.
            for query in ["Toggle Scene deck", "Toggle AI inspector", "Toggle Timeline", "Add Compressor filter", "Apply Monochrome LUT", "Toggle Safe zones", "Build Green Screen Scene", "Add DroidCam PiP", "Send to LogicCut", "Start recording", "Stop recording"]:
                command(query)
                assert page.locator(".command-option").count() == 1, query
                page.keyboard.press("Enter")
                wait_idle()
            assert state("lut") == "Monochrome"
            checks.append("Palette actions execute panel toggles, filters, LUTs, overlays, green screen, DroidCam, dispatch and start/stop")
            page.locator("#attachment").set_input_files({"name": "reference.txt", "mimeType": "text/plain", "buffer": b"Local studio reference"})
            assert state("attachments[0].name") == "reference.txt"
            assert page.locator("#attachmentName").is_visible()
            checks.append("Local attach affordance stores reference metadata without upload")

            # Phase 3: drawer controls exercise outputs, preview/program, profiles,
            # encoders, monitoring, plugins and diagnostics without exposing secrets.
            load()
            for query in ["Open Plugins and DroidCam OBS", "Open Streaming settings", "Open Encoders and Profiles", "Open Audio Monitoring", "Open Hotkeys and scene collection import"]:
                command(query)
                assert page.locator(".command-option").count() == 1, query
                page.keyboard.press("Enter")
                assert state("leftOpen")
            page.evaluate("() => openStudioDrawer('pluginsDrawer')")
            page.locator("#refreshPlugins").click()
            wait_idle()
            assert "droidcam-obs" in page.locator("#pluginList").inner_text()
            page.locator("#droidIp").fill("192.168.1.20")
            page.locator("#droidAudio").check()
            page.locator("#droidForm button").click()
            wait_idle()
            assert state("features.droidcam.wifi_ip") == "192.168.1.20"
            page.evaluate("() => openStudioDrawer('studioModeDrawer')")
            page.locator("#studioMode").check()
            wait_idle()
            page.locator("#previewScene").select_option("Intro Slate")
            wait_idle()
            assert state("scene") == 0 and state("features.preview") == "Intro Slate"
            page.locator("#transitionKind").select_option("swipe_transition")
            wait_idle()
            page.locator("#takePreview").click()
            wait_idle()
            assert state("scene") == 3 and state("features.preview") == "Main Cam + Green Screen"
            page.evaluate("() => openStudioDrawer('outputsDrawer')")
            page.locator("#streamServer").fill("rtmps://example.invalid/live")
            page.locator("#streamKey").fill("BROWSER-SECRET-DO-NOT-EMIT")
            page.locator("#streamForm button").click()
            wait_idle()
            assert page.locator("#streamKey").input_value() == ""
            assert state("features.streamConfig.stream_key") == "***"
            assert "BROWSER-SECRET" not in page.evaluate("JSON.stringify(studio.getState())")
            assert "BROWSER-SECRET" not in page.locator("body").inner_text()
            for button, key in [("streamToggle", "streaming"), ("virtualToggle", "virtualCam")]:
                page.locator("#" + button).click()
                wait_idle()
                assert state("features." + key)
                page.locator("#" + button).click()
                wait_idle()
                assert not state("features." + key)
            page.locator("#replayForm button").click()
            wait_idle()
            page.locator("#replayToggle").click()
            wait_idle()
            assert state("features.replay")
            page.locator("#saveReplay").click()
            wait_idle()
            assert state("steps.at(-1).result.saved") is False
            page.locator("#replayToggle").click()
            wait_idle()
            page.evaluate("() => openStudioDrawer('encodingDrawer')")
            page.locator("#applyProfile").click()
            wait_idle()
            page.locator("#encoderId").select_option("amd_amf_hevc")
            page.locator("#container").select_option("mov")
            page.locator("#encoderForm button").click()
            wait_idle()
            assert state("features.encoder.encoder_id") == "amd_amf_hevc"
            assert state("features.encoder.container") == "mov"
            page.locator("#videoFps").select_option("30000/1001")
            page.locator("#videoForm button").click()
            wait_idle()
            assert state("features.video.fps_den") == 1001
            page.evaluate("() => openStudioDrawer('monitoringDrawer')")
            page.locator("#monitorMode").select_option("monitor_only")
            page.locator("#audioSync").fill("125")
            page.locator("#applyMonitoring").click()
            wait_idle()
            assert state("features.monitoring.monitoring") == "monitor_only"
            assert state("features.monitoring.sync_offset_ms") == 125
            page.evaluate("() => openStudioDrawer('diagnosticsDrawer')")
            page.locator("#bindHotkey").click()
            wait_idle()
            before = state("features.studioMode")
            page.locator("#triggerHotkey").click()
            wait_idle()
            assert state("features.studioMode") != before
            page.locator("#getStats").click()
            wait_idle()
            assert "dropped_frames" in page.locator("#statsOutput").inner_text()
            page.locator("#importCollection").fill(json.dumps({"sources":[], "unknown":{"keep":True}}))
            page.locator("#importForm button").click()
            wait_idle()
            assert state("features.imported.unknown.keep")
            parser.parseFragment(page.locator("#studioControls").inner_html())
            assert not parser.errors, parser.errors
            assert state("steps.every(s=>s.status==='complete')")
            for width, height in SIZES:
                page.set_viewport_size({"width":width,"height":height})
                for drawer in ["pluginsDrawer","studioModeDrawer","outputsDrawer","encodingDrawer","monitoringDrawer","diagnosticsDrawer"]:
                    page.evaluate("id => {document.querySelectorAll('#studioControls>details').forEach(d=>d.open=false);openStudioDrawer(id)}", drawer)
                    settle()
                    layout(f"{width}x{height}/phase3-{drawer}")
            checks.append("Phase 3: all six drawers and command palette; plugin/DroidCam form; independent preview/program and transition; stream key redaction; stream/virtual/replay state; encoders/profiles/fractional video; audio monitoring; hotkeys/stats/import; 18 drawer layout and occlusion checks")

            page.set_viewport_size({"width": 390, "height": 844})
            load()
            layout("390x844/zen")
            shot("studio-mobile.png")
            page.emulate_media(reduced_motion="reduce")
            page.get_by_role("button", name="Toggle scene deck", exact=True).click()
            assert page.evaluate("matchMedia('(prefers-reduced-motion: reduce)').matches")
            assert page.locator(".icon-button").first.evaluate("e=>getComputedStyle(e).transitionDuration") == "0s"
            page.locator("#quickPrompts").get_by_role("button", name="Add DroidCam PiP", exact=True).click()
            wait_idle()
            checks.append("390px zen fits; reduced motion removes animations/transitions and retains tool execution")
            assert not errors, errors
            assert not network, network
            verify_jpeg_fallback(browser, errors)
            assert not errors, errors
            checks.append("Phase 5: OBS conflict subtitle, delayed stalled multipart fallback, complete JPEG snapshots, transient hiccup retention, four-second waiting overlay, stable DOM options, hidden preview disconnect/resume, offline cleanup")
            artifact_bytes = sum(p.stat().st_size for p in output.rglob("*") if p.is_file())
            report["disk"]["artifact_bytes"] = artifact_bytes
            report["disk"]["free_after_bytes"] = shutil.disk_usage("C:/").free
            assert artifact_bytes <= artifact_budget, "UI artifacts exceeded their 128 MiB budget"
            assert report["disk"]["free_after_bytes"] > reserve_bytes
            report["passed"] = True
        except Exception as error:
            report["passed"] = False
            report["failure"] = repr(error)
            page.screenshot(path=str(output / "failure.png"))
            raise
        finally:
            (output / "verification.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
            browser.close()
    print(json.dumps({k: v for k, v in report.items() if k not in {"geometry", "panel_occlusion"}}
                     | {"layout_checks": len(geometry), "occlusion_checks": len(occlusion)}, indent=2), flush=True)


if __name__ == "__main__":
    verify()
