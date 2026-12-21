"""Automatic, non-destructive energy cuts. No model weights or editor required.

All code is original. Energy identifies likely speech, not meaning or clearance.
Protected windows take priority over the condensed duration budget.
"""
from __future__ import annotations

import json
import math
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave

import numpy as np

SCRATCH = Path(r'C:/Users/bcw19/agent-tools/videorc-impl-20261221')


def _number(value, name, minimum=0):
    if isinstance(value, bool):
        raise ValueError(f'{name} must be a finite number')
    try:
        value = float(value)
    except (TypeError, ValueError) as exc:
        raise ValueError(f'{name} must be a finite number') from exc
    if not math.isfinite(value) or value < minimum:
        raise ValueError(f'{name} must be finite and at least {minimum}')
    return value


def load_markers(path_or_list):
    """Accept a marker list or a UTF-8 JSON sidecar (list or {markers: []})."""
    if path_or_list is None:
        return []
    data = path_or_list
    if isinstance(data, (str, Path)):
        path = Path(data)
        if path.stat().st_size > 2_000_000:
            raise ValueError('Marker sidecar exceeds 2 MB')
        data = json.loads(path.read_text(encoding='utf-8-sig'))
    if isinstance(data, dict):
        data = data.get('markers')
    if not isinstance(data, list) or len(data) > 10000:
        raise ValueError('Expected at most 10000 markers')
    result, ids = [], set()
    for index, row in enumerate(data):
        if not isinstance(row, dict):
            raise ValueError('Each marker must be an object')
        kind = row.get('kind', 'marker')
        title = row.get('title', '')
        identifier = str(row.get('id', f'marker-{index + 1}'))
        if kind not in ('marker', 'clip_mark'):
            raise ValueError('Invalid marker kind')
        if not isinstance(title, str) or len(title) > 120 or any(ord(c) < 32 for c in title):
            raise ValueError('Marker title must be a single line of at most 120 characters')
        if not identifier or identifier in ids:
            raise ValueError('Marker identifiers must be unique')
        ids.add(identifier)
        result.append(dict(id=identifier, timestamp_s=_number(row.get('timestamp_s'), 'timestamp_s'),
                           title=title, kind=kind, source=str(row.get('source', 'session'))))
    return sorted(result, key=lambda m: (m['timestamp_s'], m['id']))


def _run(command):
    process = subprocess.run(list(map(str, command)), stdin=subprocess.DEVNULL, capture_output=True,
                             timeout=1800, creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    if process.returncode:
        raise ValueError(process.stderr.decode('utf-8', 'replace')[-1500:])
    return process.stdout


def _probe(path):
    return json.loads(_run(['ffprobe', '-v', 'error', '-show_format', '-show_streams', '-of', 'json', path]))


def _merge(ranges, duration):
    merged = []
    for start, end in sorted((max(0., a), min(duration, b)) for a, b in ranges):
        if end <= start:
            continue
        if merged and start <= merged[-1][1] + 1e-7:
            merged[-1][1] = max(merged[-1][1], end)
        else:
            merged.append([start, end])
    return merged


def _subtract(ranges, removed):
    result = []
    for start, end in ranges:
        cursor = start
        for a, b in removed:
            if a >= end:
                break
            if b <= cursor:
                continue
            if a > cursor:
                result.append([cursor, min(a, end)])
            cursor = max(cursor, b)
        if cursor < end:
            result.append([cursor, end])
    return result


def _energy(path, work):
    wav = work / 'analysis.wav'
    _run(['ffmpeg', '-nostdin', '-v', 'error', '-i', path, '-map', '0:a:0', '-vn',
          '-ac', '1', '-ar', '16000', '-c:a', 'pcm_s16le', '-threads', '1', wav])
    # Read bounded batches; the decoded WAV is the only duration-sized allocation.
    levels = []
    with wave.open(str(wav), 'rb') as reader:
        while block := reader.readframes(320 * 1000):
            samples = np.frombuffer(block, dtype='<i2').astype(np.float32) / 32768
            samples = np.pad(samples, (0, (-len(samples)) % 320))
            levels.extend(np.sqrt(np.mean(samples.reshape(-1, 320) ** 2, axis=1)).tolist())
    return np.asarray(levels)


def plan_clean_cut(media_path, mode='clean', target_seconds=None, markers=None, silence_db=-38.0,
                   min_silence_s=.65, pad_s=.12, marker_pad_s=3., clip_window_s=30.):
    """Build chronological source ranges, preserving all explicit session marks."""
    source = Path(media_path).resolve(strict=True)
    if mode not in ('clean', 'condensed'):
        raise ValueError('mode must be clean or condensed')
    silence_db = _number(silence_db, 'silence_db', -120)
    if silence_db > 0:
        raise ValueError('silence_db must be at most zero')
    min_silence_s = _number(min_silence_s, 'min_silence_s', .02)
    pad_s = _number(pad_s, 'pad_s')
    marker_pad_s = _number(marker_pad_s, 'marker_pad_s')
    clip_window_s = _number(clip_window_s, 'clip_window_s')
    target = _number(900 if target_seconds is None else target_seconds, 'target_seconds', .02)
    info = _probe(source)
    duration = _number(info['format']['duration'], 'source duration', .001)
    marks = load_markers(markers)
    if any(m['timestamp_s'] > duration for m in marks):
        raise ValueError('Marker timestamp is beyond the source duration')
    protected = _merge([(max(0, m['timestamp_s'] - (clip_window_s if m['kind'] == 'clip_mark' else marker_pad_s)),
                         m['timestamp_s'] + (2 if m['kind'] == 'clip_mark' else marker_pad_s)) for m in marks], duration)
    SCRATCH.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='clean-cut-', dir=SCRATCH) as temp:
        energy = _energy(source, Path(temp))
    silent = energy < 10 ** (silence_db / 20)
    edges = np.flatnonzero(np.diff(np.r_[False, silent, False])).reshape(-1, 2)
    dead = []
    for a, b in edges:
        start, end = a * .02, min(duration, b * .02)
        if end - start >= min_silence_s or a == 0 or b == len(silent):
            dead.append([start + (pad_s if a else 0), end - (pad_s if b < len(silent) else 0)])
    clean = _subtract([[0., duration]], _merge(dead, duration))
    keep = _merge(clean + protected, duration)
    if mode == 'condensed':
        # Keep the complete first/last five seconds even when deliberately quiet.
        required = _merge(protected + [[0., min(5., duration)], [max(0., duration - 5.), duration]], duration)
        budget = max(0., target - sum(b - a for a, b in required))
        candidates = []
        for a, b in _subtract(clean, required):
            while a < b - 1e-7:
                end = min(b, a + 8.)
                frames = energy[int(a / .02):max(int(a / .02) + 1, math.ceil(end / .02))]
                candidates.append((float(np.mean(frames)) if len(frames) else 0., a, end))
                a = end
        selected = []
        for _, a, b in sorted(candidates, key=lambda c: (-c[0], c[1])):
            if budget < .02:
                break
            end = min(b, a + budget)
            selected.append([a, end])
            budget -= end - a
        keep = _merge(required + selected, duration)
    chapters = []
    for mark in marks:
        t = mark['timestamp_s']
        remapped = sum(max(0., min(b, t) - a) for a, b in keep if a <= t)
        chapters.append({**mark, 'source_timestamp_s': t, 'timestamp_s': round(remapped, 6)})
    output_duration = sum(b - a for a, b in keep)
    return dict(mode=mode, source_duration_s=duration, output_duration_s=output_duration,
                removed_seconds=max(0., duration - output_duration), keep_ranges=keep,
                protected_markers=marks, chapters=chapters,
                target_seconds=target if mode == 'condensed' else None,
                target_exceeded=mode == 'condensed' and output_duration > target + 1e-6)


def render_clean_cut(media_path, output_path, **options):
    """Render to a new MP4/WAV; existing files and source aliases are refused."""
    source, output = Path(media_path).resolve(strict=True), Path(output_path).absolute()
    if output.exists() or output.resolve() == source:
        raise ValueError('Choose a new output path; originals and existing exports are read-only')
    if output.suffix.lower() not in ('.mp4', '.wav'):
        raise ValueError('Output must be .mp4 or .wav')
    plan = plan_clean_cut(source, **options)
    ranges = plan['keep_ranges']
    if not ranges:
        raise ValueError('No speech or protected windows; no output created')
    video = output.suffix.lower() == '.mp4' and any(s['codec_type'] == 'video' for s in _probe(source)['streams'])
    if output.suffix.lower() == '.mp4' and not video:
        raise ValueError('MP4 output requires a video source; use WAV for audio')
    filters, labels = [], []
    count = len(ranges)
    if count > 1:
        filters.append(f'[0:a:0]asplit={count}' + ''.join(f'[as{i}]' for i in range(count)))
        if video:
            filters.append(f'[0:v:0]split={count}' + ''.join(f'[vs{i}]' for i in range(count)))
    for i, (a, b) in enumerate(ranges):
        audio_input = f'as{i}' if count > 1 else '0:a:0'
        filters.append(f'[{audio_input}]atrim=start={a:.6f}:end={b:.6f},asetpts=PTS-STARTPTS[a{i}]')
        if video:
            video_input = f'vs{i}' if count > 1 else '0:v:0'
            filters.append(f'[{video_input}]trim=start={a:.6f}:end={b:.6f},setpts=PTS-STARTPTS[v{i}]')
            labels.append(f'[v{i}][a{i}]')
        else:
            labels.append(f'[a{i}]')
    filters.append(''.join(labels) + f'concat=n={count}:v={int(video)}:a=1' + ('[v][a]' if video else '[a]'))
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='clean-render-', dir=SCRATCH) as temp:
        work = Path(temp)
        graph = work / 'filters.txt'
        graph.write_text(';'.join(filters), encoding='utf-8')
        staged = work / ('render' + output.suffix.lower())
        command = ['ffmpeg', '-nostdin', '-v', 'error', '-i', source, '-/filter_complex', graph,
                   '-filter_complex_threads', '1']
        if video:
            command += ['-map', '[v]', '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '20', '-threads', '2']
        command += ['-map', '[a]', '-c:a', 'aac' if video else 'pcm_s16le']
        if video:
            command += ['-ar', '48000', '-movflags', '+faststart']
        _run(command + [staged])
        # Exclusive create prevents race-time overwrites; clean incomplete copies on failure.
        with output.open('xb') as destination:
            try:
                with staged.open('rb') as stream:
                    shutil.copyfileobj(stream, destination)
            except BaseException:
                destination.close()
                output.unlink(missing_ok=True)
                raise
    return {**plan, 'output': str(output), 'original_preserved': True}
