"""Every test module is run by tools/production/tests.sh, or is named here with the reason it is not."""
from pathlib import Path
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


def named(runner):
    """Modules the runner names, in commands or as a required packaging-host check."""
    return set(re.findall(r'\btests\.(test_[a-z0-9_]+)', runner))


class RunnerInventory(unittest.TestCase):
    def test_every_module_is_run_or_retired(self):
        present = {path.stem for path in (ROOT/'tests').glob('test_*.py')}
        run = named((ROOT/'tools/production/tests.sh').read_text())
        self.assertGreater(len(run), 100)
        self.assertEqual(sorted(present - run - set(RETIRED)), [], 'run by nothing')
        self.assertEqual(sorted((run | set(RETIRED)) - present), [], 'named but missing')
        self.assertEqual(sorted(run & set(RETIRED)), [], 'both run and retired')


if __name__ == '__main__':
    unittest.main()
