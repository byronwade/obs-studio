"""Real subscription turns, independent libobs reads, and finally-based restoration."""
import hashlib
import json
import time
import uuid
from studio_verification import Gateway, ROOT, auth_hash, write_report


def main():
    report=dict(passed=False,turns=[],checks=[],restoration={})
    original_auth=auth_hash()
    scene_name='Phase 8 AI '+uuid.uuid4().hex[:8]
    with Gateway('ai-live',live=True) as app:
        baseline=app.api('bootstrap')
        assert baseline['studio']['obs_mode']=='native'
        saved_settings=baseline['settings']
        saved_collection=app.tool('obs_export_scene_collection')
        mic=next(s for s in baseline['studio']['studio']['audio_sources'] if 'Shure MV7+' in s['name'])
        camera=next(i['source'] for s in baseline['studio']['scenes'] for i in s['items'] if 'c922' in i['source']['name'].lower())
        mic_before=app.api('native_state',dict(source_id=mic['id']))
        report.update(executable_sha256=hashlib.sha256(app.exe.read_bytes()).hexdigest(),subscription=app.api('subscription_probe'),native_before=mic_before)
        def check(condition,label):
            assert condition,label
            report['checks'].append(label)
        def turn(prompt,verify):
            before=app.api('native_state',dict(source_id=mic['id']))
            record=app.stream(prompt)
            print(json.dumps(dict(turn=len(report['turns'])+1,total_ms=record['total_ms'],ttft_ms=record['model_ttft_ms'],tools=[c['tool'] for c in record['result']['cards']])),flush=True)
            report['turns'].append(record)
            check(record['result']['engine']=='ChatGPT subscription','Live subscription engine: turn '+str(len(report['turns'])))
            check(record['result']['cards'] and all(c['status']=='done' for c in record['result']['cards']),'Every proposed tool executed: turn '+str(len(report['turns'])))
            check(record['model_ttft_ms'] is not None,'Actual provider output events: turn '+str(len(report['turns'])))
            check(record['progress_first_ms']<1000,'Immediate progress within one second: turn '+str(len(report['turns'])))
            time.sleep(.6)
            after=app.api('native_state',dict(source_id=mic['id']))
            record.update(native_before=before,native_after=after,verified=verify(after))
            check(record['verified'],'Independent state verified: turn '+str(len(report['turns'])))
        try:
            turn(f'Create a test scene named "{scene_name}" and switch Program to it. Use its scene name when selecting it; Studio accepts a scene name in scene_id as well as an identifier. Do not start any outputs.',lambda state:state['program']==scene_name and any(s['name']==scene_name for s in app.tool('obs_list_scenes')['scenes']))
            turn(f'Mute the microphone "{mic["name"]}" and set its mixer gain to -7 dB. Leave all other sources alone.',lambda state:state['audio']['muted'] and abs(state['audio']['gain_db']+7)<.05)
            turn(f'Unmute the microphone "{mic["name"]}" while keeping its gain at -7 dB.',lambda state:not state['audio']['muted'] and abs(state['audio']['gain_db']+7)<.05)
            turn('Enable Studio Mode, put the Program scene named "Program" into Preview, choose the Cut transition, and take Preview to Program. Keep recording and streaming stopped.',lambda state:state['program']=='Program' and app.tool('obs_list_transitions')['preview']==scene_name)
            turn(f'Put scene "{scene_name}" into Preview, choose a 300 ms Fade, and take it to Program.',lambda state:state['program']==scene_name and app.tool('obs_list_transitions')['preview']=='Program')
            app.tool('obs_select_scene',dict(name='Program'))
            turn(f'Apply a warm workshop color grade to source "{camera["name"]}" in scene "Program" using the Studio grade action. Set exposure, contrast, temperature, tint and saturation to 0 and look to warm.',lambda _:app.api('native_state',dict(source_id=camera['id'],filter='Studio look'))['filter']['enabled'])
            report['native_lut']=app.api('native_state',dict(source_id=camera['id'],filter='Studio look'))
            media=ROOT/'target/phase6-narration.wav'
            assert media.is_file(),'Existing narration fixture required; run media verification first'
            media_hash=hashlib.sha256(media.read_bytes()).hexdigest()
            turn(f'Propose a silence-trim edit for local recording "{media}". Create the review proposal only; wait for review before applying.',lambda _:app.api('proposal')['status']=='proposed')
            proposal=app.api('proposal')
            report['proposal']=proposal
            reviewed=app.api('proposal_review',dict(id=proposal['id']))
            check(reviewed['status']=='reviewed','Test operator explicitly reviews the proposed edit')
            turn(f'Apply the reviewed silence-trim proposal with id {proposal["id"]}. Queue its new output and preserve the input recording.',lambda _:app.api('proposal')['status']=='applied')
            queued=app.api('proposal')['job']['id']
            deadline=time.monotonic()+120
            while True:
                job=app.api('logiccut_jobs')[queued]
                if job['status'] in ['done','error']:break
                assert time.monotonic()<deadline,'LogicCut job timed out'
                time.sleep(.2)
            check(job['status']=='done' and job['result']['original_preserved'],'Live AI applied edit executes through real LogicCut bridge')
            check(hashlib.sha256(media.read_bytes()).hexdigest()==media_hash,'Live AI edit preserves original recording bytes')
            report['logiccut_job']=job
            report['logiccut_health']=app.api('logiccut_inspect')
            report['passed']=True
        finally:
            # Test scenes and filters belong to this process; restore the complete
            # original in-memory collection before shutting the process down.
            app.tool('obs_set_studio_mode',dict(enabled=False))
            app.tool('obs_import_scene_collection',dict(json_or_path=saved_collection))
            app.tool('obs_select_scene',dict(name=baseline['studio']['active_scene']))
            app.tool('obs_select_camera',dict(device_id=camera['settings']['video_device_id'],name=camera['name']))
            app.api('settings',saved_settings)
            restored=app.api('bootstrap')
            restored_mic=next(s for s in restored['studio']['studio']['audio_sources'] if s['name']==mic['name'])
            native=app.api('native_state',dict(source_id=restored_mic['id']))
            names=sorted(s['name'] for s in restored['studio']['scenes'])
            expected=sorted(s['name'] for s in baseline['studio']['scenes'])
            deadline=time.monotonic()+10
            while not app.api('preview')['has_non_black_frame'] and time.monotonic()<deadline:time.sleep(.1)
            report['restoration']=dict(scene_names_match=names==expected,no_test_scenes=scene_name not in names,native_audio_restored=abs(native['audio']['gain_db']-mic_before['audio']['gain_db'])<.05 and native['audio']['muted']==mic_before['audio']['muted'],camera_restored=app.api('preview')['has_non_black_frame'],native=native)
            report['real_auth_unchanged']=auth_hash()==original_auth
            report['passed']=report['passed'] and all(report['restoration'][key] for key in ['scene_names_match','no_test_scenes','native_audio_restored','camera_restored']) and report['real_auth_unchanged']
            write_report('phase8-ai-verification.json',report)
    assert report['passed'],'Live AI verification or restoration failed'


if __name__=='__main__':main()
