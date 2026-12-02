"""Run the 0.8.0 Windows checkpoint with source-owned fixtures and bounded subprocesses."""
import argparse
import csv
from hashlib import file_digest
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import time


ROOT = Path(__file__).resolve().parents[1]


def load(path):
    return json.loads(path.read_text(encoding='utf-8'))


def verify_window(path):
    report = load(path)
    if not (report['ok'] and report['accepted_presents'] == 12
            and report['unique_back_buffer_images'] == 12 and report['resize_count'] == 1
            and report['used_all_buffers_at_each_size'] and report['format'] == 'R8G8B8A8_UNORM'
            and report['draws'] == 12 and report['dispatches'] == 0 and len(report['frames']) == 12):
        raise ValueError(f'invalid window summary: {path}')
    with (path.parent / report['frames_csv']).open(encoding='utf-8', newline='') as stream:
        csv_rows = list(csv.DictReader(stream))
    if len(csv_rows) != 12:
        raise ValueError(f'invalid frame CSV: {path}')
    hashes = []
    for i, (frame, row) in enumerate(zip(report['frames'], csv_rows)):
        w, h = (320, 240) if i < 6 else (384, 272)
        raw = path.parent / f'frame-{i:02}.rgba'
        with raw.open('rb') as stream:
            digest = file_digest(stream, 'sha256').hexdigest()
        if not (frame['frame'] == i and (frame['width'], frame['height']) == (w, h)
                and raw.stat().st_size == w * h * 4
                and digest == frame['rgba_sha256'] == frame['offscreen_sha256'] == row['rgba_sha256']
                and frame['draws'] == 1 and frame['triangles'] == 12
                and frame['present_hresult'] == 0 and frame['offscreen_match'] and frame['cpu_match']):
            raise ValueError(f'invalid window frame: {raw}')
        hashes.append(digest)
    return hashes


def legacy_pixels(path):
    evidence = load(path)
    scenes = {}
    for fixture in evidence['fixtures']:
        events = {event['kind']: event for event in fixture['events']}
        with (path.parent / (fixture['scene'] + '.rgba')).open('rb') as stream:
            digest = file_digest(stream, 'sha256').hexdigest()
        if events['present']['status'] != 0 or digest != events['pixels']['sha256']:
            raise ValueError(f'invalid legacy fixture: {path}')
        scenes[fixture['scene']] = digest
    return scenes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, default=ROOT / 'work' / 'checkpoint')
    parser.add_argument('--baseline-legacy', type=Path)
    parser.add_argument('--baseline-texture', type=Path, help='Require the two original 2D texture hashes from a prior validation.json')
    parser.add_argument('--keyboard', action='store_true', help='Require the native proof window to receive foreground focus')
    parser.add_argument('--binutils', type=Path, default=Path(r'C:\msys64\mingw64\bin'))
    options = parser.parse_args()
    output = options.out.resolve()
    output.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    env['PATH'] = str(options.binutils) + os.pathsep + env['PATH']
    env['CARGO_TARGET_DIR'] = str(ROOT / 'target')
    commands = {}
    summary = {'schema': 'uee-window-checkpoint/1', 'commands': commands, 'ok': False}

    def save():
        (output / 'validation.json').write_text(json.dumps(summary, indent=2) + '\n', encoding='utf-8')

    def run(name, cmd, timeout, expected=0):
        start = time.monotonic()
        cmd = list(map(str, cmd))
        with (output / (name + '.stdout.log')).open('wb') as stdout, (output / (name + '.stderr.log')).open('wb') as stderr:
            with subprocess.Popen(cmd, cwd=ROOT, env=env, stdout=stdout, stderr=stderr) as proc:
                try:
                    code = proc.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    subprocess.run(['taskkill', '/PID', str(proc.pid), '/T', '/F'], stdout=stdout, stderr=stderr, timeout=15, check=False)
                    if proc.poll() is None:
                        proc.kill()
                    proc.wait(timeout=10)
                    code = 'TIMEOUT'
        commands[name] = {'command': cmd, 'exit': code, 'expected': expected, 'seconds': round(time.monotonic() - start, 2)}
        save()
        print(f'{name}: {code} (expected {expected})', flush=True)
        if code != expected:
            raise RuntimeError(f'{name} failed; see {output}')

    try:
        cargo = shutil.which('cargo', path=env['PATH'])
        run('metadata', [cargo, 'metadata', '--format-version', '1', '--locked', '--offline'], 60)
        run('build', [cargo, 'build', '--workspace', '--release', '--locked', '--offline'], 900)
        run('workspace-tests', [cargo, 'test', '--workspace', '--release', '--locked', '--offline'], 900)
        text = (output / 'workspace-tests.stdout.log').read_text(encoding='utf-8', errors='replace')
        counts = re.findall(r'^test result: .*? (\d+) passed; (\d+) failed; (\d+) ignored;', text, re.M)
        summary['workspace_tests'] = {key: sum(int(row[i]) for row in counts) for i, key in enumerate(('passed', 'failed', 'ignored'))}
        uee = ROOT / 'target' / 'release' / 'uee.exe'
        app = uee.with_name('XBOX-Inspector.exe')
        for binary in (app, uee):
            with binary.open('rb') as stream:
                summary.setdefault('binaries', {})[binary.name] = file_digest(stream, 'sha256').hexdigest()
        run('uee-selftest', [uee, 'selftest'], 45)
        run('app-selftest', [app, 'selftest'], 45)
        owned = output / 'owned-fixture'
        run('make-fixture', [uee, 'make-fixture', owned], 30)
        run('fixture-launch', [uee, 'launch', '--package', owned, '--log-dir', output / 'launch'], 45)
        blocked = output / 'blocked-profile-canary'
        blocked.mkdir()
        for name in ('game_scarlett_master.exe', 'appxmanifest.xml', 'MicrosoftGame.Config'):
            (blocked / name).write_bytes(b'not a title or executable: authorization-gate canary\n')
        run('blocked-profile', [uee, 'gate', blocked, '--profile', 'gta6-xbox-series'], 30, expected=14)
        gate = load(output / 'blocked-profile.stdout.log')
        if gate['status'] != 'BLOCKED_AUTHORIZATION' or gate['launchable']:
            raise ValueError('protected profile did not remain blocked')
        run('gpu-proof', [uee, 'gpu-proof', '--log-dir', output / 'gpu-proof'], 90)
        run('gpu-bench', [uee, 'gpu-bench', '--reps', '3', '--log-dir', output / 'gpu-bench'], 120)
        run('depth3d', [cargo, 'test', '-p', 'uee-d3d12', '--release', '--locked', '--offline', '--test', 'depth3d', '--', '--test-threads=1'], 120)
        run('depth-texture', [cargo, 'test', '-p', 'uee-d3d12', '--release', '--locked', '--offline', '--test', 'depth3d', 'depth_texture', '--', '--nocapture', '--test-threads=1'], 120)
        texture_log = (output / 'depth-texture.stderr.log').read_text(encoding='utf-8', errors='replace')
        fixture = re.search(r'texture evidence: ([0-9a-f]{64}) ([0-9a-f]{64}) mismatches_wrong_upload=(\d+)', texture_log)
        if not fixture:
            raise ValueError('missing texture fixture evidence')
        summary['depth_texture'] = {'gpu_sha256': [fixture[1], fixture[2]], 'wrong_upload_pixel_mismatches': int(fixture[3])}
        if options.baseline_texture is not None:
            expected = load(options.baseline_texture)['depth_texture']['gpu_sha256']
            summary['texture_same_as_baseline'] = [fixture[1], fixture[2]] == expected
            if not summary['texture_same_as_baseline']:
                raise ValueError('original texture fixture pixels changed')
        samples = re.findall(r'array evidence: layer=([01]) mip=([01]) sha256=([0-9a-f]{64}) wrong_layer=(\d+) wrong_mip=(\d+)', texture_log)
        if (sorted((layer, mip) for layer, mip, *_ in samples) != [('0', '0'), ('0', '1'), ('1', '0'), ('1', '1')]
                or len({row[2] for row in samples}) != 4
                or any(min(int(wrong_layer), int(wrong_mip)) <= 1_000 for _, _, _, wrong_layer, wrong_mip in samples)):
            raise ValueError('invalid texture array evidence')
        summary['depth_texture_array'] = [
            {'layer': int(layer), 'mip': int(mip), 'gpu_sha256': digest, 'wrong_layer': int(wrong_layer), 'wrong_mip': int(wrong_mip)}
            for layer, mip, digest, wrong_layer, wrong_mip in samples
        ]
        legacy = output / 'legacy-window'
        run('legacy-window', [app, 'runtime-proof', legacy], 90)
        summary['legacy_pixels'] = legacy_pixels(legacy / 'runtime-evidence.json')
        if options.baseline_legacy is not None:
            summary['legacy_same_as_baseline'] = summary['legacy_pixels'] == legacy_pixels(options.baseline_legacy)
            if not summary['legacy_same_as_baseline']:
                raise ValueError('legacy proof pixels changed')
        window = output / 'window'
        artifacts = []
        for rep in range(1, 4):
            run(f'window-{rep}', [uee, 'window-proof', '--log-dir', window / str(rep)], 90)
            report, = (window / str(rep)).glob('*/window-proof.json')
            artifacts.append(report)
        hashes = [verify_window(report) for report in artifacts]
        summary['window_reports'] = [p.relative_to(output).as_posix() for p in artifacts]
        summary['window_deterministic'] = all(run_hashes == hashes[0] for run_hashes in hashes[1:])
        if not summary['window_deterministic']:
            raise ValueError('window pixel hashes differ across repetitions')
        if options.keyboard:
            run('keyboard', [uee, 'window-proof', '--keyboard', '--log-dir', output / 'keyboard'], 90)
            keyboard_report, = (output / 'keyboard').glob('*/window-proof.json')
            keyboard_hashes = verify_window(keyboard_report)
            keyboard_data = load(keyboard_report)
            if not (keyboard_data['keyboard_match'] and keyboard_hashes[:3] == hashes[0][:3]
                    and all(a != b for a, b in zip(keyboard_hashes[3:], hashes[0][3:]))):
                raise ValueError('keyboard proof did not produce the expected rendered response')
            summary['keyboard_report'] = keyboard_report.relative_to(output).as_posix()
        summary['ok'] = True
    finally:
        save()


if __name__ == '__main__':
    main()