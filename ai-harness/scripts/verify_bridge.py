"""Exercise the real Rust StudioState through the optional Tauri browser bridge.
No npm, server, external network, production LogicCut, or capture devices.
"""
from pathlib import Path
import json,subprocess,threading,shutil
from playwright.sync_api import sync_playwright
from verify_ui import launch_browser,ROOT,PROTOTYPE

def main():
    assert shutil.disk_usage('C:/').free > 8 * 2**30 + 128 * 2**20
    child=subprocess.Popen([str(ROOT/'target/debug/logiccut-studio.exe'),'--ipc-test'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,encoding='utf-8',creationflags=subprocess.CREATE_NO_WINDOW)
    lock=threading.Lock();calls=[];errors=[];network=[]
    def invoke(command,args=None):
        with lock:
            calls.append(command)
            child.stdin.write(json.dumps({'command':command,'args':args or {}})+'\n');child.stdin.flush()
            line=child.stdout.readline()
            assert line, 'Rust IPC exited: '+str(child.poll())
            response=json.loads(line)
            if not response['ok']:raise RuntimeError(response['error'])
            return response['result']
    try:
        with sync_playwright() as p:
            browser=launch_browser(p.chromium,[])
            page=browser.new_page(viewport={'width':1440,'height':900})
            page.on('pageerror',lambda e:errors.append(str(e)))
            page.on('request',lambda r:network.append(r.url) if r.url.startswith(('http:','https:')) else None)
            page.expose_binding('rustInvoke',lambda source,command,args=None:invoke(command,args))
            page.add_init_script("window.__TAURI_INTERNALS__={invoke:(command,args)=>window.rustInvoke(command,args)}")
            page.goto(PROTOTYPE.as_uri());page.wait_for_selector('#runtimeBadge')
            def state(expr):return page.evaluate('studio.getState().'+expr)
            def idle():page.wait_for_function('!studio.getState().busy')
            assert state('scenes.length')==4 and state('backend')=='mock_fallback'
            for prompt in ['Build Green Screen Scene','Add DroidCam PiP','Route six audio tracks','Add LUT','Export scene collection']:
                page.evaluate('p=>studio.submit(p)',prompt);idle()
            assert state('scenes[0].sources[0].tracks.length')==6
            assert state('steps.every(s=>s.status==="complete" && s.result!==null)')
            page.evaluate("studio.setPanel('left',true)")
            page.get_by_role('button',name='Intro Slate',exact=True).click();idle();assert state('scene')==3
            page.get_by_role('button',name='Main Cam + Green Screen',exact=True).click();idle()
            page.get_by_role('button',name='Hide DroidCam Overhead',exact=True).click();idle();assert not state('scenes[0].sources[1].visible')
            page.get_by_role('button',name='Show DroidCam Overhead',exact=True).click();idle();assert state('scenes[0].sources[1].visible')
            row=page.locator('.source[data-source="presenter"]');row.locator('summary').click();row.get_by_role('button',name='Compressor',exact=True).click();idle();assert not state('scenes[0].sources[0].filters.includes("Compressor")')
            row.locator('summary').click();row.locator('select').select_option(label='Compressor');idle();assert state('scenes[0].sources[0].filters.includes("Compressor")')
            page.get_by_role('button',name='Toggle audio track 6',exact=True).click();idle();assert not state('scenes[0].sources[0].tracks.includes(6)')
            page.get_by_role('button',name='Start recording',exact=True).click();idle();assert state('recording')
            page.wait_for_function('studio.getState().liveFrame?.recording?.active')
            page.get_by_role('button',name='Stop recording',exact=True).click();idle();assert state('recorded')
            manifest=Path(state('runtime.recording.manifest_path'));assert manifest.is_file()
            page.evaluate("studio.submit('Send to LogicCut')");idle();assert state('steps.some(s=>s.tool==="logiccut_dispatch")')
            manifest.unlink()
            # Invalid operations remain visible as failed cards, without false UI success.
            page.evaluate('studio.submit(\'{"name":"obs_create_scene","input":{"name":"Intro Slate"}}\')');idle();assert state('steps.some(s=>s.status==="failed")')
            # Empty scene selections must still leave a working canvas and routing UI.
            page.evaluate('studio.submit(\'{"name":"obs_create_scene","input":{"name":"Empty"}}\')');idle()
            page.evaluate("studio.submit('Switch to Empty')");idle();assert state('scenes[studio.getState().scene].sources.length')==0
            # Phase 3 forms use the real Rust IPC path with the mock backend.
            # No capture startup, phone connection or network output is permitted.
            page.evaluate("studio.submit('Switch to Main Cam + Green Screen')");idle()
            page.evaluate("openStudioDrawer('pluginsDrawer')")
            page.locator('#refreshPlugins').click();idle()
            assert 'droidcam-obs' in page.locator('#pluginList').inner_text()
            assert state('features.plugins.length') >= 30
            source_count=state('scenes[0].sources.length')
            page.locator('#droidIp').fill('192.168.1.20')
            page.locator('#droidForm button').click();idle()
            assert state('scenes[0].sources.length') == source_count, 'DroidCam configuration duplicated an existing labeled source'
            page.evaluate("openStudioDrawer('studioModeDrawer')")
            page.locator('#studioMode').check();idle()
            page.locator('#previewScene').select_option('Intro Slate');idle()
            assert state('scene') == 0
            page.locator('#transitionKind').select_option('swipe_transition');idle()
            page.locator('#takePreview').click();idle()
            assert state('scene') == 3
            page.evaluate("openStudioDrawer('outputsDrawer')")
            page.locator('#streamServer').fill('rtmps://example.invalid/live')
            page.locator('#streamKey').fill('BRIDGE-SECRET-DO-NOT-EMIT')
            page.locator('#streamForm button').click();idle()
            assert page.locator('#streamKey').input_value() == ''
            for button,key in [('streamToggle','streaming'),('virtualToggle','virtualCam')]:
                page.locator('#'+button).click();idle();assert state('features.'+key)
                page.locator('#'+button).click();idle();assert not state('features.'+key)
            page.evaluate("studio.submit('Start virtual camera')");idle();assert state('features.virtualCam')
            assert page.locator('#virtualToggle').inner_text() == 'Stop virtual camera'
            page.evaluate("studio.submit('Stop virtual camera')");idle();assert not state('features.virtualCam')
            page.locator('#replayForm button').click();idle()
            page.locator('#replayToggle').click();idle();assert state('features.replay')
            page.locator('#saveReplay').click();idle()
            page.locator('#replayToggle').click();idle();assert not state('features.replay')
            page.evaluate("openStudioDrawer('encodingDrawer')")
            page.locator('#applyProfile').click();idle()
            page.locator('#container').select_option('mov')
            page.locator('#encoderForm button').click();idle()
            page.locator('#recordButton').click();idle();assert state('recording')
            page.locator('#recordButton').click();idle();assert not state('recording')
            assert state('runtime.recording.config.container') == 'mov'
            Path(state('runtime.recording.manifest_path')).unlink()
            page.locator('#videoFps').select_option('30000/1001')
            page.locator('#videoForm button').click();idle()
            page.evaluate("openStudioDrawer('monitoringDrawer')")
            page.locator('#monitorMode').select_option('monitor_only')
            page.locator('#applyMonitoring').click();idle()
            page.evaluate("openStudioDrawer('diagnosticsDrawer')")
            page.locator('#bindHotkey').click();idle()
            page.locator('#triggerHotkey').click();idle()
            page.locator('#getStats').click();idle()
            assert 'dropped_frames' in page.locator('#statsOutput').inner_text()
            assert 'BRIDGE-SECRET' not in page.evaluate('JSON.stringify(studio.getState())')
            assert 'BRIDGE-SECRET' not in page.locator('body').inner_text()
            page.locator('#importCollection').fill(json.dumps({'sources':[{'name':'Imported','id':'scene','settings':{'items':[]}}]}))
            page.locator('#importForm button').click();idle()
            assert state('scenes[0].name') == 'Imported'
            assert not errors,errors
            assert not network,network
            browser.close()
        assert child.poll() is None
        expected={'studio_list_plugins','studio_configure_droidcam','studio_set_studio_mode','studio_set_preview_scene','studio_set_transition','studio_transition_to_program','studio_configure_stream','studio_start_stream','studio_stop_stream','studio_start_virtual_cam','studio_stop_virtual_cam','studio_configure_replay_buffer','studio_start_replay_buffer','studio_save_replay','studio_stop_replay_buffer','studio_set_profile','studio_configure_encoder','studio_configure_video','studio_set_audio_mixer','studio_set_hotkey','studio_trigger_hotkey','studio_get_stats','studio_import_scene_collection','studio_bootstrap','studio_run_ai_prompt','studio_select_scene','studio_set_transform','studio_add_filter','studio_set_audio_tracks','studio_start_recording','studio_stop_recording','studio_live_preview_frame'}
        assert expected<=set(calls),expected-set(calls)
        print(json.dumps({'passed':True,'errors':errors,'external_requests':network,'rust_calls':len(calls),'commands':sorted(set(calls))},indent=2))
    finally:
        child.stdin.close()
        child.wait(timeout=15)
        assert child.returncode==0,child.stderr.read()
if __name__=='__main__':main()
