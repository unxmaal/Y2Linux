"""What the code quality check counts as a JSON lookup, and what an allowance beside Reborn permits."""
import json
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class JsonLookups(unittest.TestCase):
    def count(self, line):
        with tempfile.TemporaryDirectory(prefix='cq-') as folder:
            source = Path(folder) / 'crates/a/src/lib.rs'
            source.parent.mkdir(parents=True)
            source.write_text(f'fn f() {{ {line} }}\n')
            check = runpy.run_path(str(ROOT / 'tools/development/code-quality.py'))
            return sum(check['measure']([(Path(folder), lambda path: 'a')], Path(folder))['json_lookups'].values())

    def test_a_lookup_is_counted(self):
        self.assertEqual(self.count('g(value["state"], &value["a"]["b"]);'), 3)

    def test_a_list_of_one_word_is_no_lookup(self):
        self.assertEqual(self.count('g(&["health"]);'), 0)


class Allowance(unittest.TestCase):
    """Reborn's tools/code-quality-extra.json, which only mogrix's rules put there: figures on top of the baseline."""
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='cq-')
        self.addCleanup(temp.cleanup)
        self.linux, self.reborn = Path(temp.name, 'Y2Linux'), Path(temp.name, 'Y2Reborn')
        self.script = self.linux/'tools/development/code-quality.py'
        self.script.parent.mkdir(parents=True)
        shutil.copy(ROOT/'tools/development/code-quality.py', self.script)
        self.baseline = self.script.with_name('code-quality-baseline.json')
        self.extra = self.reborn/'tools/code-quality-extra.json'
        self.extra.parent.mkdir(parents=True)
        self.code('app/player', 2)
        self.known = {'unwrap': {'reborn/player': 2}}
        self.baseline.write_text(json.dumps(self.known))

    def code(self, crate, unwraps):
        path = self.reborn/crate/'src/lib.rs'
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('fn f() {\n' + '    a.unwrap();\n' * unwraps + '}\n')

    def allow(self, figures):
        self.extra.write_text(json.dumps(figures))

    def check(self, *args):
        done = subprocess.run([sys.executable, str(self.script), *args], text=True, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT)
        return done.returncode, done.stdout

    def test_without_the_file_all_is_as_before(self):
        self.assertEqual(self.check(), (0, ''))
        self.code('app/player', 3)
        self.assertEqual(self.check(), (1, 'unwrap: reborn/player: 2 -> 3\n'))
        self.code('app/player', 1)
        self.assertEqual(self.check(), (0, '1 figures improved: record them with --update\n'))

    def test_a_used_allowance_is_named(self):
        self.code('app/player', 5)
        self.code('crates/guest', 4)
        self.allow({'unwrap': {'reborn/player': 3, 'reborn/guest': 4}})
        self.assertEqual(self.check(), (0, 'allowance used: unwrap: reborn/guest: 0 + 4\n'
                                           'allowance used: unwrap: reborn/player: 2 + 3\n'))

    def test_nothing_exceeds_baseline_and_allowance(self):
        self.code('app/player', 6)
        self.allow({'unwrap': {'reborn/player': 3}})
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn('unwrap: reborn/player: 2 + 3 -> 6\n', said)

    def test_a_crate_in_neither_file_stays_at_none(self):
        self.code('app/player', 5)
        self.code('crates/guest', 1)
        self.allow({'unwrap': {'reborn/player': 3}})
        code, said = self.check()
        self.assertEqual(code, 1)
        self.assertIn('unwrap: reborn/guest: 0 -> 1\n', said)

    def test_an_allowance_larger_than_needed_is_a_warning(self):
        # No failure: the baseline has slack where main improved without --update.
        self.code('app/player', 3)
        self.allow({'unwrap': {'reborn/player': 3, 'reborn/gone': 1}})
        code, said = self.check()
        self.assertEqual(code, 0)
        self.assertIn('allowance used: unwrap: reborn/player: 2 + 1\n', said)
        self.assertIn('warning (allowance): unwrap: reborn/player: 3 allowed, 1 needed\n', said)
        self.assertIn('warning (allowance): unwrap: reborn/gone: 1 allowed, 0 needed\n', said)

    def test_only_figures_that_can_fail_can_be_allowed(self):
        for figures in ({'markers': {'reborn/player': 1}}, {'unwarp': {'reborn/player': 1}},
                        {'unwrap': {'reborn/player': 0}}, {'unwrap': {'reborn/player': '3'}},
                        {'unwrap': {'reborn/player': True}}, {'unwrap': 3}, []):
            with self.subTest(figures):
                self.allow(figures)
                code, said = self.check()
                self.assertEqual(code, 1)
                self.assertIn('code-quality-extra.json', said)
                self.assertNotIn('Traceback', said)
        self.extra.write_text('{')
        code, said = self.check()
        self.assertEqual((code, 'Traceback' in said), (1, False))

    def test_update_takes_nothing_from_a_tree_with_an_allowance(self):
        self.code('app/player', 5)
        self.allow({'unwrap': {'reborn/player': 3}})
        before = self.extra.read_bytes()
        code, said = self.check('--update')
        self.assertEqual(code, 1)
        self.assertIn('--update', said)
        self.assertEqual(json.loads(self.baseline.read_text()), self.known)
        self.assertEqual(self.extra.read_bytes(), before)

    def test_no_allowance_is_committed_here(self):
        self.assertEqual([p for p in ('tools/code-quality-extra.json', 'tools/development/code-quality-extra.json')
                          if (ROOT/p).exists()], [], 'mogrix alone has one: improve the code or record the baseline')


if __name__ == '__main__':
    unittest.main()
