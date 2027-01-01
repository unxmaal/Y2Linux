"""Every test module is run by tools/production/tests.sh, or is named here with the reason it is not."""
from pathlib import Path
import importlib.util
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT/'tools/production/tests.sh'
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
    'test_upkeep_tools': 'needs python3-cryptography',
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


class EveryGroupRuns(unittest.TestCase):
    """tests.sh with stand-ins for its programs; `fails` is a shell pattern of their arguments, and
    `said` what python3 prints for the groups whose arguments match `about`."""

    def run_script(self, fails, about='nothing', said=''):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'bin').mkdir()
            for name in ('python3', 'qemu-arm', 'make'):
                program = root / 'bin' / name
                program.write_text(f'#!/bin/sh\necho "{name} $*" >>{root}/calls\n'
                                   f'case "{name} $*" in {fails}) exit 3 ;; esac\n'
                                   f'case "{name} $*" in {about}) printf \'{said}\' >&2 ;; '
                                   "*) printf 'Ran 3 tests in 0.1s\\n\\nOK (skipped=2)\\n' >&2 ;; esac\n")
                program.chmod(0o755)
            text = SCRIPT.read_text().replace('/project', temporary).replace('/build', temporary)
            result = subprocess.run(['sh', '-c', text], capture_output=True, text=True,
                                    env={'PATH': f'{root}/bin:/usr/bin:/bin'})
            calls = (root / 'calls').read_text().replace(temporary, '').splitlines()
        return result, [call for call in calls if ' -m unittest ' in call], calls

    def test_a_failed_group_hides_no_other(self):
        whole, groups, everything = self.run_script('nothing')
        self.assertEqual(whole.returncode, 0, whole.stderr)
        self.assertGreater(len(groups), 5)
        first = groups[0].split()[3]
        result, ran, calls = self.run_script(f'*{first}*')
        self.assertEqual((result.returncode, ran, calls), (1, groups, everything))
        self.assertEqual(result.stdout.splitlines()[-1], f'FAILED: the group of {first}')

    def test_a_group_without_a_test_run_failed(self):
        # Also when Python calls it a success: older ones do with no test at all, every one with
        # nothing but skipped ones.
        for said in ('', 'Ran 0 tests in 0.0s\\n\\nOK\\n', 'Ran 4 tests in 0.0s\\n\\nOK (skipped=4)\\n'):
            with self.subTest(said):
                result = self.run_script('nothing', '*test_hardware_ceiling*', said)[0]
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout.splitlines()[-1], 'FAILED: the group of tests.test_hardware_ceiling')
                self.assertIn('no test ran', result.stdout)

    def test_what_the_groups_say_is_shown(self):
        result, groups, _ = self.run_script('nothing')
        self.assertEqual(result.stdout.count('Ran 3 tests'), len(groups))

    def test_no_option_stands_between_the_modules(self):
        # One Python takes them there, the container's refuses the whole line.
        for group in self.run_script('nothing')[1]:
            words = group.split()[3:]
            kinds = [word.startswith('tests.') for word in words]
            with self.subTest(words[0]):
                self.assertEqual(kinds, sorted(kinds, reverse=True))

    def test_a_failed_program_of_the_image_fails_the_run(self):
        self.assertNotEqual(self.run_script('*y2-abi-check*')[0].returncode, 0)
        result = self.run_script('*y2-abi-check*|*test_hardware_ceiling*')[0]
        self.assertEqual(result.returncode, 1)
        self.assertIn('the group of tests.test_hardware_ceiling', result.stdout)


if __name__ == '__main__':
    unittest.main()
