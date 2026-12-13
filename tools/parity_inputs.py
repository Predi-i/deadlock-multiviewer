"""Read-only input manifest and VPK tree audit; no payloads are exported."""
import argparse
from collections import Counter, defaultdict
from hashlib import sha256
import json
from pathlib import Path
import re
import struct
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / 'native/assets'
PACKAGES = {'citadel': 'citadel/pak01_dir.vpk', 'core': 'core/pak01_dir.vpk',
            'map': 'citadel/maps/dl_midtown.vpk'}


def digest(path):
    h = sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def read_tree(path):
    with path.open('rb') as f:
        signature, version, size = struct.unpack('<III', f.read(12))
        if signature != 0x55AA1234 or version not in (1, 2) or not 0 < size <= 128 * 1024**2:
            raise ValueError(f'Bad directory header: {path.name}')
        if version == 2:
            f.seek(28)
        data = f.read(size)
        if len(data) != size:
            raise ValueError(f'Truncated directory: {path.name}')
        return data


def entries(data):
    pos = 0

    def token():
        nonlocal pos
        end = data.index(b'\0', pos)
        value = data[pos:end].decode('utf-8')
        pos = end + 1
        return value

    while ext := token():
        while directory := token():
            while leaf := token():
                crc, preload, _, _, length, end = struct.unpack_from('<IHHIIH', data, pos)
                pos += 18 + preload
                if end != 0xffff or pos > len(data):
                    raise ValueError('Bad terminator or preload size')
                prefix = '' if directory == ' ' else directory + '/'
                yield ext, prefix + leaf + ('' if ext == ' ' else '.' + ext), crc, length + preload
    if pos != len(data):
        raise ValueError('Trailing bytes in directory tree')


def resource_id(key):
    """Match shared/source2_resource.rs on the uncompiled, original-case key."""
    data = key.encode('utf-8')
    high, low = 0xedabcdef ^ len(data), 0
    mul = lambda x: (x * 0x5bd1e995) & 0xffffffff
    for ofs in range(0, len(data), 4):
        word = int.from_bytes(data[ofs:ofs + 4], 'little')
        if ofs + 4 > len(data):
            low = mul(low ^ word)
        else:
            word = mul(word)
            mixed = mul(word ^ (word >> 24))
            if ofs % 8:
                low = mul(low) ^ mixed
            else:
                high = mul(high) ^ mixed
    high = mul(high ^ (low >> 18))
    low = mul(low ^ (high >> 22))
    high = mul(high ^ (low >> 17))
    low = mul(low ^ (high >> 19))
    return f'{high:08x}{low:08x}'


def compare(historical, current):
    if len(set(historical)) != len(historical):
        raise ValueError('Ambiguous historical key')
    by_id, by_key = defaultdict(list), defaultdict(list)
    for row in current:
        by_id[row['id']].append(row['key'])
        by_key[row['key']].append(row['mount'])
    return {
        # A rename is a removal and an addition until provenance is established.
        'added': sorted(set(by_key) - set(historical)),
        'removed': sorted(set(historical) - set(by_key)),
        'collisions': {i: keys for i, keys in by_id.items() if len(set(keys)) > 1},
        'shadowed': {k: mounts for k, mounts in by_key.items() if len(mounts) > 1},
    }


def command(*args, optional=False, cwd=ROOT):
    try:
        return subprocess.check_output(args, cwd=cwd, text=True, timeout=30,
                                       stderr=subprocess.DEVNULL).strip()
    except (OSError, subprocess.SubprocessError):
        if not optional:
            raise
        return None


def source():
    def git(*args):
        return command('git', *args)
    files = git('ls-files', '-z', '--cached', '--others', '--exclude-standard', '--',
                'native/src', 'shared', 'extractor/src', 'tools').strip('\x00').split('\x00')
    conditional = []
    for name in sorted(files):
        if not name.endswith('.rs') or not (ROOT / name).is_file():
            continue
        lines = (ROOT / name).read_text(encoding='utf-8').splitlines()
        for i, line in enumerate(lines):
            if '#[ignore' in line or (re.search(r'is_file\(|\.exists\(|find_deadlock_root\(', line)
                                       and 'return' in '\n'.join(lines[i:i + 4])):
                conditional.append([name, i + 1, line.strip()])
    options = (ROOT / 'native/src/app/options.rs').read_text(encoding='utf-8')
    return {'revision': git('rev-parse', 'HEAD'), 'status': git('status', '--short', '--branch'),
            'diff_sha256': sha256(subprocess.check_output(
                ['git', 'diff', '--binary', 'HEAD', '--'], cwd=ROOT,
                stderr=subprocess.DEVNULL)).hexdigest(),
            'untracked': {name: digest(ROOT / name) for name in git(
                'ls-files', '--others', '--exclude-standard', '-z', '--',
                'native/src', 'extractor/src', 'shared', 'tools').split('\0') if name},
            'possible_skips': conditional,
            'option_parser_flags': sorted(set(re.findall(r'"(--[a-z-]+)"', options)))}


def audit(game, ledger, tracking):
    root = game / 'game'
    build = dict(line.split('=', 1) for line in
                 (root / 'citadel/steam.inf').read_text().splitlines() if '=' in line)
    history = [row['key'] for row in map(json.loads, (ledger / 'D.ndjson').read_text(
        encoding='utf-8').splitlines()) if row['id'].startswith('archive-')]
    if len(history) != 18079:
        raise ValueError('Missing historical definitions')
    mounts, resources, sound, vdata = {}, [], [], []
    for name, file in PACKAGES.items():
        data = read_tree(root / file)
        counts = Counter()
        for ext, key, crc, length in entries(data):
            counts[ext] += 1
            if ext in ('vpcf_c', 'vsndevts_c', 'vdata_c'):
                key = key.removesuffix('_c')
                target = {'vpcf_c': resources, 'vsndevts_c': sound, 'vdata_c': vdata}[ext]
                target.append({'mount': name, 'key': key, 'id': resource_id(key),
                               'crc': f'{crc:08x}', 'length': length})
        mounts[name] = {'file': file, 'entries': sum(counts.values()), 'types': counts,
                        'tree_sha256': sha256(data).hexdigest()}
    demos = sorted((root / 'citadel/replays').glob('*.dem'))
    demos.append(ASSETS / 'demo/broadcast.bin')
    assets = {folder: sorted(f.relative_to(ASSETS / folder).as_posix()
                             for f in (ASSETS / folder).rglob('*.glb'))
              for folder in ('heroes', 'heroes-lod', 'combat/world-models')}
    if not all(assets.values()) or len(demos) < 2:
        raise ValueError('Missing mounted replay or prepared asset family')
    tools = {tool: command(tool, '--version', optional=True)
             for tool in ('node', 'cargo', 'rustc', 'protoc')}
    tools['python'] = sys.version.split()[0]
    return {
        'application': source(),
        'tracking': command('git', 'rev-parse', 'HEAD', cwd=tracking),
        'dependencies': {dep.name: digest(dep / 'Cargo.toml') for dep in
                         (ROOT.parent / 'reference/haste',
                          ROOT.parent / 'deadlock-mod-manager/packages/source2-model')},
        'tools': tools, 'gpu': command('nvidia-smi',
            '--query-gpu=name,driver_version,memory.total', '--format=csv', optional=True),
        'installed': build, 'replay_build': 'unknown until header validated',
        'recordings': {demo.name: {'size': demo.stat().st_size, 'sha256': digest(demo)}
                       for demo in demos},
        'prepared': assets, 'mounts': mounts,
        'differences': compare(history, resources), 'particles': resources,
        'sound_events': sound, 'vdata': vdata,
    }


if __name__ == '__main__':
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument('game', type=Path)
    args.add_argument('ledger', type=Path)
    args.add_argument('tracking', type=Path)
    params = args.parse_args()
    json.dump(audit(params.game, params.ledger, params.tracking), sys.stdout, sort_keys=True)
