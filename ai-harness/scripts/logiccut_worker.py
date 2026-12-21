"""Isolated LogicCut jobs. Inputs are read-only; all caches/outputs stay in this harness."""
import contextlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import wave

REPO = Path(r'C:\Users\bcw19\Documents\Codex\2026-12-11\i-need-a-lot-of-videos\logiccut')
ROOT = Path(__file__).resolve().parents[1]
TEMP_ROOT = Path(r'C:/Users/bcw19/agent-tools/videorc-impl-20261221/worker-cache')
sys.dont_write_bytecode = True


def run(command):
    proc = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, timeout=540,
                          creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    if proc.returncode:
        raise RuntimeError(proc.stderr.decode('utf-8', 'replace')[-1500:])
    return proc.stdout


def media_file(value):
    text = str(value).replace('\\', '/')
    if text.startswith('//') or '..' in text.split('/') or not Path(value).is_absolute():
        raise ValueError('Select a normal absolute local media path')
    p = Path(value).resolve(strict=True)
    if not p.is_file() or p.suffix.lower() not in ['.wav','.mp4','.mkv','.mov','.webm','.avi','.flac','.mp3','.m4a','.aac','.ogg']:
        raise ValueError('Select an existing local media file')
    return p


def main(preset, output, config):
    output = Path(output).resolve()
    if not output.is_relative_to(ROOT / 'target' / 'logiccut-jobs'):
        raise ValueError('Job output must stay inside ai-harness/target/logiccut-jobs')
    output.mkdir(parents=True, exist_ok=True)
    work = TEMP_ROOT / output.name
    work.mkdir(parents=True, exist_ok=True)
    if shutil.disk_usage(ROOT).free < 9 * 1024**3:
        raise ValueError('Processing paused: keep C: above 8 GiB free')
    if preset == 'export':
        source = media_file(config.get('file', ''))
        mode = config.get('preset', 'master')
        filters = {'master': 'scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2',
                   'shorts': 'scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920',
                   'clip': 'scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2'}
        if mode not in filters:
            raise ValueError('Unknown export preset')
        destination = output / f'{mode}.mp4'
        command = ['ffmpeg', '-nostdin', '-v', 'error']
        source_duration = None
        if config.get('tail'):
            info = json.loads(run(['ffprobe', '-v', 'error', '-show_format', '-of', 'json', str(source)]))
            source_duration = float(info['format']['duration'])
            seconds = float(config.get('seconds', 30))
            if not math.isfinite(source_duration) or source_duration <= 0 or seconds not in [30, 60]:
                raise ValueError('Replay requires a readable recording and 30 or 60 seconds')
            command += ['-ss', str(max(0, source_duration - seconds))]
        command += ['-i', str(source)]
        if mode in ['shorts', 'clip']:
            seconds = float(config.get('seconds', 30))
            if not 1 <= seconds <= 180:
                raise ValueError('Clip duration must be 1-180 seconds')
            command += ['-t', str(seconds)]
        command += ['-vf', filters[mode], '-c:v', 'libx264', '-threads', '2', '-preset', 'veryfast', '-crf', '20', '-c:a', 'aac', '-ar', '48000', '-movflags', '+faststart', str(destination)]
        run(command)
        return dict(preset=preset, output=str(destination), original_preserved=True,
                    source_end_s=source_duration, review_required=True)
    sys.path.insert(0, str(REPO))
    # Redirect the imported runtime's scratch root before importing media modules.
    from logiccut import common
    common.ROOT = work
    os.environ['TMP'] = str(work)
    os.environ['TEMP'] = str(work)
    os.environ['PYTHONDONTWRITEBYTECODE'] = '1'
    from logiccut.common import ff, ffmpeg, probe
    if preset in ['clean-cut', 'condensed']:
        from logiccut.clean_cut import render_clean_cut
        source = media_file(config.get('file', ''))
        info = probe(source)
        video = 'video' in info
        markers = config.get('markers')
        if config.get('markers_file'):
            sidecar = Path(config['markers_file']).resolve(strict=True)
            if sidecar.suffix.lower() != '.json' or not sidecar.is_relative_to((ROOT / 'target/recordings').resolve()):
                raise ValueError('Marker sidecars must be JSON in target/recordings')
            markers = sidecar
        result = render_clean_cut(source, output / ('review.mp4' if video else 'review.wav'),
                                  mode='clean' if preset == 'clean-cut' else 'condensed',
                                  markers=markers, target_seconds=config.get('target_seconds'))
        result.update(preset=preset, review_required=True,
                      segments=[dict(start=a, end=b) for a, b in result['keep_ranges']])
        (output / 'receipt.json').write_text(json.dumps(result, indent=2), encoding='utf-8')
        return result
    if preset == 'crispvoice':
        from logiccut import intake
        from logiccut.crispvoice import export
        source = media_file(config.get('file', ''))
        # Explicit raw microphone processing; preserve picture and create a fresh master.
        info = intake.streams(source)
        destination = output / ('master.mp4' if 'video' in info else 'master.wav')
        result = export(dict(file=str(source), out=str(destination), audio_track=config.get('audio_track', 0),
                             crispvoice=dict(enabled=True, required=True, cache_dir=str(work / 'crispvoice-cache'))))
        if 'target_lufs' in config:
            target = float(config['target_lufs'])
            if not -24 <= target <= -9:
                raise ValueError('Target loudness must be -24 to -9 LUFS')
            mastered = output / ('loudness.mp4' if 'video' in info else 'loudness.wav')
            measure = subprocess.run(['ffmpeg', '-nostdin', '-v', 'info', '-i', str(destination), '-af', f'loudnorm=I={target}:TP=-2:LRA=11:print_format=json', '-f', 'null', '-'], stdin=subprocess.DEVNULL, capture_output=True, timeout=180, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
            text = measure.stderr.decode('utf-8', 'replace')
            measured = json.loads(text[text.rfind('{'):text.rfind('}')+1])
            loudnorm = f"loudnorm=I={target}:TP=-2:LRA=11:measured_I={measured['input_i']}:measured_TP={measured['input_tp']}:measured_LRA={measured['input_lra']}:measured_thresh={measured['input_thresh']}:offset={measured['target_offset']}:linear=true:print_format=json"
            command = ['ffmpeg', '-nostdin', '-v', 'error', '-i', str(destination), '-af', loudnorm]
            command += ['-c:v', 'copy', '-c:a', 'aac'] if 'video' in info else ['-c:a', 'pcm_s24le']
            run(command + [str(mastered)])
            result = dict(crispvoice=result, output=str(mastered), target_lufs=target, measured_input=measured)
        return dict(preset=preset, result=result, original_preserved=True, review_required=True)

    import numpy as np
    mappings = config.get('mapping') or []
    source = media_file(config.get('file') or mappings[0].get('camera'))
    info = probe(source)
    duration = max(s['seconds'] for s in info.values())
    if not 0 < duration <= 3600:
        raise ValueError('This interactive job supports recordings up to one hour')
    video = 'video' in info

    def energy(path, index):
        temp = output / f'mic-{index}.wav'
        ff('-i', path, '-vn', '-ac', 1, '-ar', 16000, '-c:a', 'pcm_s16le', temp)
        with wave.open(str(temp), 'rb') as f:
            samples = np.frombuffer(f.readframes(f.getnframes()), dtype='<i2').astype(np.float32) / 32768
        return samples

    intervals = []
    if preset == 'speaker-switch':
        if not 1 <= len(mappings) <= 8:
            raise ValueError('Provide 1–8 camera/mic mappings for a processing job; live device lists support 120 each')
        cameras = [media_file(m['camera']) for m in mappings]
        waves = [energy(media_file(m['mic']), i) for i, m in enumerate(mappings)]
        # One-second RMS windows, 3 dB hysteresis, two-second minimum hold.
        selected, held = 0, 0
        for second in range(math.ceil(duration)):
            rms = []
            for m, samples in zip(mappings, waves):
                start = round((second + float(m.get('offset', 0))) * 16000)
                section = samples[max(0, start):max(0, start) + 16000] if start >= 0 else np.array([])
                rms.append(float(np.sqrt(np.mean(section**2))) if section.size else 0)
            winner = int(np.argmax(rms))
            if held >= 2 and rms[winner] > rms[selected] * 1.413:
                selected, held = winner, 0
            end = min(duration, second + 1)
            if intervals and intervals[-1]['camera'] == selected:
                intervals[-1]['end'] = end
            else:
                intervals.append(dict(start=float(second), end=end, camera=selected))
            held += 1
    elif preset == 'silence-trim':
        cameras = [source]
        samples = energy(source, 0)
        hop = 1600
        flags = [float(np.sqrt(np.mean(samples[i:i+hop]**2))) > .00794 for i in range(0, len(samples), hop)]
        # Retain 200 ms around speech. Approved filler intervals are optional and explicit.
        keep = np.zeros(len(flags), dtype=bool)
        for i, active in enumerate(flags):
            if active:
                keep[max(0, i-2):min(len(flags), i+3)] = True
        for interval in config.get('approved_filler_intervals', []):
            a, b = float(interval['start']), float(interval['end'])
            keep[max(0, int(a*10)):min(len(keep), int(b*10))] = False
        begin = None
        for i, active in enumerate([*keep, False]):
            if active and begin is None:
                begin = i / 10
            if not active and begin is not None:
                intervals.append(dict(start=begin, end=min(duration, i/10), camera=0))
                begin = None
        if not intervals:
            raise ValueError('No speech above threshold; no output created')
    else:
        raise ValueError('Unknown preset')

    if len(intervals) > 300:
        raise ValueError('More than 300 cuts; use a shorter review excerpt')
    parts = []
    for index, segment in enumerate(intervals):
        destination = work / f'part-{index:04}.mkv'
        if video:
            # Camera image is selected by mic energy, while the original main mix is retained.
            camera = cameras[segment['camera']]
            offset = float(mappings[segment['camera']].get('offset', 0)) if preset == 'speaker-switch' else 0
            ff('-ss', max(0, segment['start'] + offset), '-i', camera, '-ss', segment['start'], '-i', source,
               '-t', segment['end'] - segment['start'], '-map', '0:v:0', '-map', '1:a:0',
               '-vf', 'scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30',
               '-c:v', 'libx264', '-preset', 'veryfast', '-crf', 20, '-c:a', 'pcm_s16le', destination)
        else:
            ff('-ss', segment['start'], '-i', source, '-t', segment['end']-segment['start'], '-vn', '-c:a', 'pcm_s16le', destination)
        parts.append(destination)
        if shutil.disk_usage(ROOT).free < 8.5 * 1024**3:
            raise ValueError('Job stopped to preserve 8 GiB free space; partial review segments retained')
    manifest = work / 'parts.txt'
    manifest.write_text('\n'.join("file '" + p.as_posix().replace("'", "'\\''") + "'" for p in parts), encoding='utf-8')
    destination = output / ('review.mkv' if video else 'review.wav')
    ff('-f', 'concat', '-safe', 0, '-i', manifest, '-c', 'copy', destination)
    result = dict(preset=preset, output=str(destination), segments=intervals, original_preserved=True, review_required=True,
                  audio='Original main mix on retained intervals', filler_removal='Only explicitly approved intervals')
    (output / 'receipt.json').write_text(json.dumps(result, indent=2), encoding='utf-8')
    return result


if __name__ == '__main__':
    try:
        config = json.load(sys.stdin)
        with contextlib.redirect_stdout(sys.stderr):
            result = main(sys.argv[1], sys.argv[2], config)
        print(json.dumps(result))
    except Exception as exc:
        print(json.dumps(dict(error=f'{type(exc).__name__}: {exc}')))
        raise SystemExit(1)
