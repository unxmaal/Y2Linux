"""What the code quality check counts as a JSON lookup."""
from pathlib import Path
import runpy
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


if __name__ == '__main__':
    unittest.main()
