"""Isolated synthetic-media checks; never open a production episode."""
import hashlib
import json
from pathlib import Path
import subprocess
import wave

import numpy as np
import pytest

from logiccut.clean_cut import load_markers, plan_clean_cut, render_clean_cut, SCRATCH


@pytest.fixture
def media(tmp_path):
    path = tmp_path / 'source.wav'
    samples = np.zeros(40 * 16000, dtype='<i2')
    for a, b, gain in [(2, 7, .2), (12, 18, .6), (22, 29, .3), (34, 38, .2)]:
        t = np.arange((b - a) * 16000) / 16000
        samples[a * 16000:b * 16000] = np.sin(2 * np.pi * 220 * t) * gain * 32767
    with wave.open(str(path), 'wb') as stream:
        stream.setparams((1, 2, 16000, 0, 'NONE', 'not compressed'))
        stream.writeframes(samples.tobytes())
    return path


def covered(ranges, a, b):
    return any(start <= a + 1e-6 and end >= b - 1e-6 for start, end in ranges)


def test_markers_roundtrip_sort_and_validation(tmp_path):
    marks = [dict(id='b', timestamp_s=8, title='Clip', kind='clip_mark', source='live'),
             dict(id='a', timestamp_s=3, title='A', kind='marker')]
    sidecar = tmp_path / 'take.markers.json'
    sidecar.write_text(json.dumps(dict(markers=marks)), encoding='utf-8')
    assert load_markers(sidecar) == load_markers(marks)
    assert [m['id'] for m in load_markers(sidecar)] == ['a', 'b']
    assert load_markers(None) == []
    for patch in [dict(timestamp_s=-1), dict(timestamp_s=float('nan')), dict(kind='other'),
                  dict(title='a\nb'), dict(title='x' * 121), dict(timestamp_s=True)]:
        with pytest.raises((ValueError, TypeError)):
            load_markers([{**marks[0], **patch}])
    with pytest.raises(ValueError):
        load_markers([marks[0], marks[0]])


def test_clean_removes_dead_air_and_protects_marker_windows(media):
    plain = plan_clean_cut(media)
    assert 22 < plain['output_duration_s'] < 24
    assert plain['keep_ranges'][0][0] == pytest.approx(1.88, abs=.03)
    marks = [dict(id='m', timestamp_s=9, title='Quiet beat'),
             dict(id='c', timestamp_s=33, title='Replay', kind='clip_mark')]
    plan = plan_clean_cut(media, markers=marks, marker_pad_s=1, clip_window_s=3)
    assert covered(plan['keep_ranges'], 8, 10)
    assert covered(plan['keep_ranges'], 30, 35)
    assert plan['removed_seconds'] < plain['removed_seconds']
    assert plan['source_duration_s'] == 40


def test_condensed_budget_hook_close_salience_and_marks(media):
    plan = plan_clean_cut(media, mode='condensed', target_seconds=18,
                          markers=[dict(id='m', timestamp_s=21, title='Protected')], marker_pad_s=1)
    assert covered(plan['keep_ranges'], 0, 5)
    assert covered(plan['keep_ranges'], 35, 40)
    assert covered(plan['keep_ranges'], 20, 22)
    assert covered(plan['keep_ranges'], 12, 17.8)  # loudest non-required passage wins
    assert plan['output_duration_s'] == pytest.approx(18)
    assert plan['keep_ranges'] == sorted(plan['keep_ranges'])
    overflow = plan_clean_cut(media, mode='condensed', target_seconds=2)
    assert overflow['target_exceeded']
    assert overflow['output_duration_s'] == 10
    assert plan_clean_cut(media, mode='condensed')['output_duration_s'] <= 40


def test_chapter_clock_uses_kept_source_time(media):
    plan = plan_clean_cut(media, markers=[dict(id='a', timestamp_s=14, title='Chapter')], marker_pad_s=0)
    chapter = plan['chapters'][0]
    expected = sum(max(0, min(b, 14) - a) for a, b in plan['keep_ranges'] if a <= 14)
    assert chapter['timestamp_s'] == pytest.approx(expected)
    assert chapter['source_timestamp_s'] == 14
    assert chapter['timestamp_s'] < 14


@pytest.mark.parametrize('options', [dict(mode='bad'), dict(target_seconds=0), dict(pad_s=-1),
                                    dict(silence_db=float('nan')), dict(min_silence_s=0),
                                    dict(markers=[dict(timestamp_s=41)])])
def test_rejects_invalid_plans(media, options):
    with pytest.raises(ValueError):
        plan_clean_cut(media, **options)


def test_real_ffmpeg_audio_video_render_preserves_original(media, tmp_path):
    video = tmp_path / 'input.mp4'
    flags = dict(capture_output=True, check=True, timeout=60,
                 creationflags=getattr(subprocess, 'CREATE_NO_WINDOW', 0))
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-f', 'lavfi', '-i',
                    'color=c=blue:s=160x90:r=10:d=40', '-i', str(media),
                    '-filter_threads', '1', '-c:v', 'libx264', '-threads', '1', '-c:a', 'aac',
                    '-ar', '48000', '-t', '40', str(video)], **flags)
    before = hashlib.sha256(video.read_bytes()).hexdigest()
    output = tmp_path / 'clean.mp4'
    result = render_clean_cut(video, output)
    assert result['original_preserved'] is True
    assert hashlib.sha256(video.read_bytes()).hexdigest() == before
    info = json.loads(subprocess.run(['ffprobe', '-v', 'error', '-show_format', '-show_streams',
                                     '-of', 'json', str(output)], **flags).stdout)
    assert {s['codec_type'] for s in info['streams']} == {'audio', 'video'}
    assert float(info['format']['duration']) == pytest.approx(result['output_duration_s'], abs=.25)
    subprocess.run(['ffmpeg', '-nostdin', '-v', 'error', '-i', str(output), '-f', 'null', '-'], **flags)
    wav = render_clean_cut(media, tmp_path / 'clean.wav', mode='condensed', target_seconds=18)
    with wave.open(wav['output'], 'rb') as stream:
        assert stream.getnframes() / stream.getframerate() == pytest.approx(18, abs=.02)
    for path in (video, output):
        with pytest.raises(ValueError):
            render_clean_cut(video, path)


def test_all_silent_source_requires_protection(tmp_path):
    source = tmp_path / 'silent.wav'
    with wave.open(str(source), 'wb') as stream:
        stream.setparams((1, 2, 16000, 0, 'NONE', 'not compressed'))
        stream.writeframes(bytes(16000 * 2 * 3))
    assert plan_clean_cut(source)['keep_ranges'] == []
    with pytest.raises(ValueError):
        render_clean_cut(source, tmp_path / 'empty.wav')
    assert plan_clean_cut(source, markers=[dict(timestamp_s=1)])['output_duration_s'] == 3
