import unittest

from parity_inputs import compare, entries, resource_id


class InputTests(unittest.TestCase):
    def test_hash_matches_source_and_raw_pm(self):
        for path, ref in [
            ('particles/abilities/ghost/ghost_life_drain_beam.vpcf', '02813e6a3681c1e1'),
            ('particles/abilities/ghost/ghost_life_drain.vpcf', '1b51ddd94e1f0c48'),
            ('particles/abilities/melee/melee_parry.vpcf', 'ea4556457abca994'),
            ('particles/upgrades/spellbreaker_parry.vpcf', '6b4f505eb46ba97f'),
        ]:
            self.assertEqual(resource_id(path), ref)

    def test_rename_addition_removal_collision_and_shadow(self):
        baseline = ['removed', 'old', 'present']
        current = [dict(key=k, id=i, mount=m) for k, i, m in
                   [('present', '1', 'core'), ('new', '2', 'citadel'),
                    ('added', '2', 'map'), ('present', '1', 'map')]]
        self.assertEqual(compare(baseline, current), {
            'removed': ['old', 'removed'], 'added': ['added', 'new'],
            'collisions': {'2': ['new', 'added']},
            'shadowed': {'present': ['core', 'map']},
        })
        with self.assertRaises(ValueError):
            compare(['same', 'same'], [])

    def test_malformed_tree_is_not_an_empty_inventory(self):
        for data in (b'', b'vpcf_c\0missing', b'\0extra'):
            with self.assertRaises(ValueError):
                list(entries(data))


if __name__ == '__main__':
    unittest.main()
