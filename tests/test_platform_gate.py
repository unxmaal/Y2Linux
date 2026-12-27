"""tools/development/platform-gate.sh says GATE OK only when every stage ended well (stand-ins for cargo and python3)."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CARGO = '''#!/bin/sh
echo "$CARGO_TERM_COLOR $*" >>"$CALLS"
case "$*" in *reborn_reads_the_platform*) stage=contract ;; *) stage=$1 ;; esac
[ "$stage" = contract ] && [ "$STAGE" != contract ] && echo 'test result: ok. 1 passed; 0 failed'
[ "$stage" = "$STAGE" ] || exit 0
printf '%b' "$SAYS"
exit "$STATUS"
'''
PYTHON = '''#!/bin/sh
case "$*" in
    *platform_recorded.py*) stage=goldens; echo "$*" >>"$CALLS.recorded"
        [ "$STAGE" = goldens ] || printf 'OK\\n7 of 7 recorded cases compared\\n' ;;
    *unittest*) stage=inventory; [ "$STAGE" = inventory ] || echo OK ;;
    *code-quality*) stage=quality ;; *record-compat*) stage=records ;; *reborn-contract*) stage=cases ;;
esac
[ "$stage" = "$STAGE" ] || exit 0
printf '%b' "$SAYS"
exit "$STATUS"
'''
# The power conversation needs a user namespace.
UNSHARE = '#!/bin/sh\nexit "${NO_NAMESPACE:-0}"\n'


class PlatformGate(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix='gate-'))
        self.addCleanup(shutil.rmtree, self.root)
        self.gate = self.root/'Y2Linux/tools/development/platform-gate.sh'
        self.gate.parent.mkdir(parents=True)
        (self.root/'Y2Linux/platform').mkdir()
        (self.root/'Y2Reborn').mkdir()
        shutil.copy(ROOT/'tools/development/platform-gate.sh', self.gate)
        for name, text in (('cargo', CARGO), ('python3', PYTHON), ('unshare', UNSHARE)):
            path = self.root/'bin'/name
            path.parent.mkdir(exist_ok=True)
            path.write_text(text)
            path.chmod(0o755)

    def run_gate(self, stage='', status=0, says='', **more):
        environment = {'PATH': f'{self.root}/bin:/usr/bin:/bin', 'CALLS': str(self.root/'calls'), 'STAGE': stage,
                       'STATUS': str(status), 'SAYS': says, 'CARGO_TERM_COLOR': 'always', **more}
        return subprocess.run(['sh', str(self.gate)], env=environment, capture_output=True, text=True, timeout=60)

    def refused(self, *arguments, **more):
        done = self.run_gate(*arguments, **more)
        self.assertNotEqual(done.returncode, 0, done.stdout)
        self.assertNotIn('GATE OK', done.stdout)
        self.assertIn('GATE FAIL', done.stdout)

    def test_all_well_is_ok(self):
        done = self.run_gate()
        self.assertEqual((done.returncode, done.stdout.splitlines()[-1:]), (0, ['GATE OK']), done.stdout + done.stderr)

    def test_a_stage_that_is_killed_or_fails_without_a_word(self):
        for stage in ('fmt', 'clippy', 'check', 'test', 'build', 'quality', 'goldens', 'inventory', 'records', 'cases', 'contract'):
            for status in (1, 137):
                with self.subTest(stage=stage, status=status):
                    self.refused(stage, status)

    def test_a_last_line_that_looks_well_does_not_hide_the_status(self):
        self.refused('test', 101, 'test result: ok. 9 passed; 0 failed\\n')
        self.refused('goldens', 1, 'OK\\n7 of 7 recorded cases compared\\n')
        self.refused('inventory', 1, 'OK\\n')
        self.refused('contract', 101, 'test result: ok. 1 passed; 0 failed\\n')

    def test_a_warning_is_refused_and_cargo_is_asked_for_no_colour(self):
        self.refused('clippy', 0, 'warning: unused variable\\n')
        self.refused('check', 0, 'warning: unused variable\\n')
        self.assertEqual({line.split()[0] for line in (self.root/'calls').read_text().splitlines()}, {'never'})

    def test_the_recorded_cases_are_counted_and_none_is_left_out(self):
        for more in ({}, {'Y2_ALL_TESTS': '1'}):
            done = self.run_gate(**more)
            self.assertIn('7 of 7 recorded cases compared', done.stdout.splitlines())
        self.assertEqual((self.root/'calls.recorded').read_text(), 'tests/platform_recorded.py\n' * 2)

    def test_a_recorded_case_that_was_not_compared_is_named(self):
        done = self.run_gate('goldens', 1, 'OK\\ngroup/lost: not compared\\n6 of 7 recorded cases compared\\n')
        self.assertEqual((done.returncode, done.stdout.splitlines()[-1]), (1, 'GATE FAIL goldens (exit 1)'))
        self.assertIn('group/lost: not compared', done.stdout)

    def test_without_a_user_namespace_the_case_is_named_and_refused_where_all_must_run(self):
        says = ("test_x (a.B) ... skipped 'no user namespace'\\nOK (skipped=1)\\n"
                '6 of 7 recorded cases compared, left out by name: power/power-conversation\\n')
        done = self.run_gate('goldens', 0, says, NO_NAMESPACE='1')
        self.assertEqual((done.returncode, done.stdout.splitlines()[-1]), (0, 'GATE OK'), done.stdout)
        self.assertIn("skipped 'no user namespace'", done.stdout)
        self.assertIn('left out by name: power/power-conversation', done.stdout)
        self.assertEqual((self.root/'calls.recorded').read_text(),
                         'tests/platform_recorded.py --without power/power-conversation\n')
        done = self.run_gate('goldens', 0, says, NO_NAMESPACE='1', Y2_ALL_TESTS='1')
        self.assertEqual((done.returncode, done.stdout.splitlines()[-1]), (1, 'GATE FAIL goldens: skipped'))

    def test_no_cases_at_all_is_refused(self):
        self.refused('goldens', 0, 'OK\\n')
        self.refused('inventory', 0, 'NO TESTS RAN\\n')

    def test_without_y2reborn_beside_it(self):
        (self.root/'Y2Reborn').rmdir()
        self.refused()


if __name__ == '__main__':
    unittest.main()
