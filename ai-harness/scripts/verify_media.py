"""Exercise actual multi-camera files with alternating microphone energy fixtures."""
import hashlib
import json
from pathlib import Path
import subprocess
import uuid
import os
import time
import urllib.parse
import urllib.request
from contextlib import contextmanager

ROOT=Path(__file__).resolve().parents[1]
OUT=ROOT/'target/phase8-media'/uuid.uuid4().hex



@contextmanager
def gateway():
    executable=Path(os.environ.get('LOGICCUT_VERIFY_EXE',ROOT/'target/release/logiccut-studio.exe'))
    metadata=ROOT/'target/phase6-server.json'
    metadata.unlink(missing_ok=True)
    child=subprocess.Popen([str(executable),'--serve-ui'],cwd=ROOT,env=dict(os.environ,LOGICCUT_MOCK_OBS='1'),stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=subprocess.CREATE_NO_WINDOW)
    http=urllib.request.build_opener(urllib.request.ProxyHandler({}))
    api=None
    try:
        deadline=time.monotonic()+45
        while not metadata.exists():
            assert child.poll() is None and time.monotonic()<deadline,'Media gateway startup failed'
            time.sleep(.05)
        parts=urllib.parse.urlsplit(json.loads(metadata.read_text())['url'])
        token=urllib.parse.parse_qs(parts.fragment)['token'][0]
        def api(op,args=None):
            req=urllib.request.Request(f'{parts.scheme}://{parts.netloc}/api',data=json.dumps(dict(op=op,args=args or {})).encode(),headers={'Content-Type':'application/json','X-Studio-Token':token})
            result=json.load(http.open(req,timeout=120))
            assert result['ok'],result.get('error')
            return result['result']
        def worker(preset,config):
            queued=api('logiccut_run',dict(preset=preset,config=config))
            deadline=time.monotonic()+600
            while True:
                job=api('logiccut_jobs')[queued['id']]
                if job['status'] in ['done','error']:
                    assert job['status']=='done',job
                    return job['result']
                assert time.monotonic()<deadline,'Processing job timed out'
                time.sleep(.25)
        yield worker,dict(path=str(executable),sha256=hashlib.sha256(executable.read_bytes()).hexdigest())
    finally:
        if api:
            try:api('shutdown')
            except Exception:pass
        try:child.wait(timeout=25)
        except subprocess.TimeoutExpired:child.terminate();child.wait(timeout=10)
        assert child.returncode==0,'Media gateway must exit cleanly'


def verify(worker,executable):
    OUT.mkdir(parents=True,exist_ok=True)
    source=ROOT/'target/phase6-narration.wav'
    original=hashlib.sha256(source.read_bytes()).hexdigest()
    def ff(*args):
        subprocess.run(['ffmpeg','-nostdin','-y','-hide_banner','-loglevel','error',*map(str,args)],check=True,capture_output=True,timeout=90,creationflags=subprocess.CREATE_NO_WINDOW)
    cameras=[]
    mics=[]
    for index,color in enumerate(['#203d78','#764623']):
        camera=OUT/f'camera-{index}.mkv'
        mic=OUT/f'microphone-{index}.wav'
        ff('-f','lavfi','-i',f'color=c={color}:s=640x360:r=30','-i',source,'-t',12,'-c:v','libx264','-preset','veryfast','-c:a','pcm_s16le',camera)
        envelope='if(lt(t,6),1,0.03)' if index==0 else 'if(lt(t,6),0.03,1)'
        ff('-i',source,'-t',12,'-af',f"volume='{envelope}':eval=frame",'-c:a','pcm_s16le',mic)
        cameras.append(camera)
        mics.append(mic)
    hashes={str(p):hashlib.sha256(p.read_bytes()).hexdigest() for p in [source,*cameras,*mics]}
    config=dict(file=str(cameras[0]),mapping=[dict(camera=str(c),mic=str(m),offset=0) for c,m in zip(cameras,mics)])
    result=worker('speaker-switch',config)
    assert {s['camera'] for s in result['segments']}=={0,1},result
    assert all(hashlib.sha256(Path(p).read_bytes()).hexdigest()==h for p,h in hashes.items())
    assert hashlib.sha256(source.read_bytes()).hexdigest()==original
    duration=float(subprocess.check_output(['ffprobe','-v','error','-show_entries','format=duration','-of','default=nw=1:nk=1',result['output']],text=True,creationflags=subprocess.CREATE_NO_WINDOW).strip())
    assert abs(duration-12)<.2,duration
    report=dict(passed=True,executable=executable,worker_sha256=hashlib.sha256((ROOT/'scripts/logiccut_worker.py').read_bytes()).hexdigest(),method='Real queued processing through the release gateway; capture explicitly mocked',fixture='Two generated camera files and speech-based alternating microphone tracks; not two physical cameras',segments=result['segments'],duration=duration,original_hashes=hashes,originals_unchanged=True,output=result['output'])
    voice=worker('crispvoice',dict(file=str(source),target_lufs=-16))
    mastered=voice['result']['output']
    measure=subprocess.run(['ffmpeg','-nostdin','-v','info','-i',mastered,'-af','loudnorm=I=-16:TP=-2:LRA=11:print_format=json','-f','null','-'],capture_output=True,text=True,timeout=90,creationflags=subprocess.CREATE_NO_WINDOW)
    text=measure.stderr
    loudness=json.loads(text[text.rfind('{'):text.rfind('}')+1])
    assert abs(float(loudness['input_i'])+16)<1,loudness
    assert float(loudness['input_tp'])<=-1.5,loudness
    report['crispvoice']=dict(passed=True,result=voice,loudness=loudness)
    # A short real media excerpt bounds codec verification cost.
    excerpt=OUT/'export-input.mkv'
    ff('-i',cameras[0],'-t',2,'-c','copy',excerpt)
    exports=[]
    for preset,width,height in [('master',1920,1080),('shorts',1080,1920),('clip',1280,720)]:
        output=worker('export',dict(file=str(excerpt),preset=preset,seconds=2))
        info=json.loads(subprocess.check_output(['ffprobe','-v','error','-show_streams','-show_format','-of','json',output['output']],text=True,creationflags=subprocess.CREATE_NO_WINDOW))
        video=next(s for s in info['streams'] if s['codec_type']=='video')
        assert (video['width'],video['height'])==(width,height),(preset,video)
        exports.append(dict(preset=preset,output=output['output'],bytes=Path(output['output']).stat().st_size,width=width,height=height,duration=info['format']['duration']))
    report['exports']=exports
    assert hashlib.sha256(source.read_bytes()).hexdigest()==original
    (ROOT/'target/phase8-media.json').write_text(json.dumps(report,indent=2))
    print(json.dumps(report,indent=2))


if __name__=='__main__':
    with gateway() as (worker,executable):verify(worker,executable)
