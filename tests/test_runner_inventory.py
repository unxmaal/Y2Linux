"""Every test module is run by tools/production/tests.sh, or is named here with the reason it is not."""
from pathlib import Path
import importlib.util
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
RETIRED = {
    'test_artifacts': 'checks the D08 build of tools/build/build.sh, not a production build',
    'test_evdev': 'M2 observer, not in the production image; its fixture no longer compiles',
    'test_pid1': 'M2 observer, not in the production image; its fixture predates the current observer',
    'test_relay': 'M2 observer, not in the production image; expects its first log format',
    'test_usb_linked': 'checks the D08 build of tools/build/build.sh, not a production build',
}


PACKAGING_HOST = {
    'test_platform_update': 'needs json-c, libsodium, libarchive and git',
    'test_reborn_splash': 'needs libdrm and Pillow',
}


def named(runner):
    """Modules the runner's commands name; a comment runs nothing."""
    commands = '\n'.join(line for line in runner.splitlines() if not line.lstrip().startswith('#'))
    return set(re.findall(r'\btests\.(test_[a-z0-9_]+)', commands))


class RunnerInventory(unittest.TestCase):
    def test_every_module_is_run_or_retired(self):
        present = {path.stem for path in (ROOT/'tests').glob('test_*.py')}
        run = named((ROOT/'tools/production/tests.sh').read_text())
        self.assertGreater(len(run), 100)
        listed = {**RETIRED, **PACKAGING_HOST}
        self.assertEqual(sorted(present - run - set(listed)), [], 'run by nothing')
        self.assertEqual(sorted((run | set(listed)) - present), [], 'named but missing')
        self.assertEqual(sorted(run & set(listed)), [], 'both run and listed as not')

    def test_the_quick_runner_leaves_out_only_named_modules(self):
        spec = importlib.util.spec_from_file_location('script_tests', ROOT/'tools/development/script-tests.py')
        quick = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(quick)
        self.assertEqual(set(quick.modules()), named((ROOT/'tools/production/tests.sh').read_text()))
        self.assertEqual({'test_' + name for name in quick.NEED_A_BUILD} - set(quick.modules()), set())

    def test_a_comment_runs_nothing(self):
        self.assertEqual(named('python3 -m unittest tests.test_a -v\n  # tests.test_b is off for now\n'), {'test_a'})


if __name__ == '__main__':
    unittest.main()
