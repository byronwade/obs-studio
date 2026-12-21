"""Exercise actual multi-camera files with alternating microphone energy fixtures."""
import hashlib
import json
from pathlib import Path
import subprocess

ROOT=Path(__file__).resolve().parents[1]
OUT=ROOT/'target/phase6-media'
PYTHON=Path(r'C:\Users\bcw19\Documents\Codex\2026-12-11\i-need-a-lot-of-videos\logiccut\.venv\Scripts\python.exe')


def main():
    OUT.mkdir(exist_ok=True)
    source=ROOT/'target/phase6-narration.wav'
    original=hashlib.sha256(source.read_bytes()).hexdigest()
    def ff(*args):
        subprocess.run(['ffmpeg','-nostdin','-y','-hide_banner','-loglevel','error',*map(str,args)],check=True,capture_output=True,timeout=90)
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
    process=subprocess.run([str(PYTHON),str(ROOT/'scripts/logiccut_worker.py'),'speaker-switch',str(ROOT/'target/logiccut-jobs/phase6-speaker-verification')],input=json.dumps(config),capture_output=True,text=True,timeout=180)
    assert process.returncode==0,process.stdout+process.stderr[-1000:]
    result=json.loads(process.stdout)
    assert {s['camera'] for s in result['segments']}=={0,1},result
    assert all(hashlib.sha256(Path(p).read_bytes()).hexdigest()==h for p,h in hashes.items())
    assert hashlib.sha256(source.read_bytes()).hexdigest()==original
    duration=float(subprocess.check_output(['ffprobe','-v','error','-show_entries','format=duration','-of','default=nw=1:nk=1',result['output']],text=True).strip())
    assert abs(duration-12)<.2,duration
    report=dict(passed=True,fixture='Two generated camera files and speech-based alternating microphone tracks; not two physical cameras',segments=result['segments'],duration=duration,original_hashes=hashes,originals_unchanged=True,output=result['output'])
    (ROOT/'target/phase6-media.json').write_text(json.dumps(report,indent=2))
    print(json.dumps(report,indent=2))


if __name__=='__main__':
    main()
