"""Verify the bundled historical GE_FireBullets / ParticleManager NPC muzzle join."""
import argparse
from collections import Counter, defaultdict
from hashlib import sha256
import json
from pathlib import Path
import re


# 6913 npc_units.m_mapWeaponInfos: muzzle and travel roots, not impact effects.
TROOPER, BOSS, DRAIN = '2b6ecfac619c1c2e', '62ffd44ed931b6f6', 'f920f20c0f1c5b74'
TRAVEL = {'0b0130b693719f60', '78277973fb33e883', '92f933f457fb8551'}
# weaponSubclass: (name, observed CP0 attachment, primary muzzle, primary count)
NPC = {
    1773848083: ('trooper_normal', 16, TROOPER, 126),
    1003135509: ('trooper_medic', 19, TROOPER, 75),
    2433738403: ('neutral_drain_creature_normal', 11, DRAIN, 56),
    1599666197: ('neutral_drain_creature_strong', 11, DRAIN, 10),
    125225046: ('neutral_drain_creature_weak', 11, DRAIN, 4),
}
# Subclass alone does not distinguish the two recorded boss variants.
BOSS_SHOTS = {(1003135509, 111956, 3300, 12792), (1773848083, 111963, 3125, 12794)}


def unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError('duplicate JSON field')
    return obj


def invalid_number(value):
    raise ValueError(f'not a JSON number: {value}')


def rows(path):
    with path.open(encoding='utf-8') as stream:
        return [json.loads(line, object_pairs_hook=unique, parse_constant=invalid_number)
                for line in stream]


def integers(row, *fields):
    if any(type(row[field]) is not int for field in fields):
        raise ValueError(f'expected integers for {fields}')


def verify(shots, events):
    slots, creates = defaultdict(list), Counter()
    muzzles = {}
    origins = 0
    for e in events:
        integers(e, 'kind', 'tick', 'index')
        kind, index = e['kind'], e['index']
        if (kind == 0) != ('create' in e) or (kind == 5) != ('binding' in e):
            raise ValueError(f'wrong event payload at index {index}')
        if kind == 0 and index in slots:
            raise ValueError(f'reused Create index {index}')
        slots[index].append(e)
        if kind == 0:
            create = e['create']
            integers(create, 'owner', 'attach_type')
            if not re.fullmatch('[0-9a-f]{16}', create['id']):
                raise ValueError(f'invalid Create ID at index {index}')
            key = e['tick'], create['owner'] & 0x3fff
            creates[key] += 1
            if create['id'] in TRAVEL:
                raise ValueError(f'{key}: direct travel Create {index}')
            if create['id'] in (TROOPER, BOSS, DRAIN):
                if key in muzzles:
                    raise ValueError(f'{key}: duplicate muzzle')
                muzzles[key] = index
        elif kind == 5:
            integers(e['binding'], 'point', 'handle', 'attach_type', 'attachment')
        elif kind == 27:
            transform = e['transform']
            integers(transform, 'point')
            # origins.rs emits only these two fields. Wire transforms always have all four.
            if transform.keys() == {'point', 'position'}:
                xyz = transform['position']
                if not isinstance(xyz, list) or len(xyz) != 3 or not all(type(v) in (float, int) for v in xyz):
                    raise ValueError(f'invalid origin at index {index}')
                origins += 1
            elif transform.keys() != {'point', 'position', 'orientation', 'interpolation_interval'}:
                raise ValueError(f'unexpected transform at index {index}')
    kinds = Counter(e['kind'] for e in events)
    kinds[27] -= origins
    if origins not in (0, 14092) or kinds != {0: 1530, 5: 1218, 7: 288, 8: 85, 9: 1300, 22: 2, 27: 5582}:
        raise ValueError('incomplete or extended ParticleManager fixture')

    identities, bosses, primary = {}, set(), Counter()
    controls = 0
    for shot in shots:
        tick, shooter, token = shot['tick'], shot['shooter'], shot['weaponSubclass']
        key = tick, shooter
        if key in identities:
            raise ValueError(f'{key}: duplicate shot')
        identities[key] = (token, shot['shotId'])
        if (tick - 1, shooter) in muzzles or (tick + 1, shooter) in muzzles:
            raise ValueError(f'{key}: adjacent-tick muzzle')
        if token not in NPC:
            if key in muzzles:
                raise ValueError(f'{key}: control matched an NPC muzzle')
            controls += 1
            continue

        if shot['fromGun'] is not True or shot['abilityAsBullet'] is not False:
            raise ValueError(f'{key}: expected ordinary NPC fire')
        name, attachment, muzzle, _ = NPC[token]
        if key not in muzzles or creates[key] != 1:
            raise ValueError(f'{key}: expected one Create for {name}')
        index = muzzles[key]
        group = slots[index]
        if [(e['tick'], e['kind']) for e in group] != [(tick, 0), (tick, 5), (tick, 9)]:
            raise ValueError(f'{key}: index {index} is not a unique Create/Bind/Release')
        create, cp = group[0]['create'], group[1]['binding']
        identities[key] += (create['id'], index, create['owner'], create['attach_type'], cp['attachment'])
        binding = cp['point'], cp['handle'], cp['attach_type'], cp['attachment']
        if create['attach_type'] != 5 or binding != (0, create['owner'], 5, attachment):
            raise ValueError(f'{key}: wrong CP0 binding on index {index}')
        if create['id'] == BOSS:
            bosses.add((token, tick, shooter, shot['shotId']))
        elif create['id'] == muzzle:
            primary[token] += 1
        else:
            raise ValueError(f'{key}: wrong muzzle for {name}')

    if bosses != BOSS_SHOTS or primary != {token: row[3] for token, row in NPC.items()}:
        raise ValueError(f'variant mismatch: primary={primary}, boss={bosses}')
    if len(shots) != 428 or controls != 155 or len(muzzles) != len(shots) - controls:
        raise ValueError('wrong corpus size, negative controls or unmatched muzzles')
    # Catch coordinated ID swaps without depending on JSON formatting or transform metadata.
    keys = sorted(key + value for key, value in identities.items())
    digest = sha256(json.dumps(keys, separators=(',', ':'), allow_nan=False).encode()).hexdigest()
    if digest != 'c7239fb9381195ffb068ddaec4b328c7f657a92a5217d15b5b7b13f8a8984236':
        raise ValueError('historical shot or muzzle identity changed')
    print(f'{len(shots)} shots, {len(muzzles)} NPC joins, {controls} negative controls')
    for token, (name, *_) in NPC.items():
        boss = next((tick for t, tick, _, _ in bosses if t == token), None)
        print(f'{name}: primary={primary[token]}' + (f', boss at {boss}' if boss else ''))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('shots', type=Path)
    parser.add_argument('trace', type=Path)
    args = parser.parse_args()
    try:
        verify(rows(args.shots), rows(args.trace))
    except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
        parser.error(str(error))
