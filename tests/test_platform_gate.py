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
    *unittest*) stage=goldens; [ "$STAGE" = goldens ] || echo OK ;;
    *code-quality*) stage=quality ;; *record-compat*) stage=records ;; *reborn-contract*) stage=cases ;;
esac
[ "$stage" = "$STAGE" ] || exit 0
printf '%b' "$SAYS"
exit "$STATUS"
'''


class PlatformGate(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp(prefix='gate-'))
        self.addCleanup(shutil.rmtree, self.root)
        self.gate = self.root/'Y2Linux/tools/development/platform-gate.sh'
        self.gate.parent.mkdir(parents=True)
        (self.root/'Y2Linux/platform').mkdir()
        (self.root/'Y2Reborn').mkdir()
        shutil.copy(ROOT/'tools/development/platform-gate.sh', self.gate)
        for name, text in (('cargo', CARGO), ('python3', PYTHON)):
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
        for stage in ('fmt', 'clippy', 'check', 'test', 'build', 'quality', 'goldens', 'records', 'cases', 'contract'):
            for status in (1, 137):
                with self.subTest(stage=stage, status=status):
                    self.refused(stage, status)

    def test_a_last_line_that_looks_well_does_not_hide_the_status(self):
        self.refused('test', 101, 'test result: ok. 9 passed; 0 failed\\n')
        self.refused('goldens', 1, 'OK\\n')
        self.refused('contract', 101, 'test result: ok. 1 passed; 0 failed\\n')

    def test_a_warning_is_refused_and_cargo_is_asked_for_no_colour(self):
        self.refused('clippy', 0, 'warning: unused variable\\n')
        self.refused('check', 0, 'warning: unused variable\\n')
        self.assertEqual({line.split()[0] for line in (self.root/'calls').read_text().splitlines()}, {'never'})

    def test_skipped_cases_are_named_and_refused_where_all_must_run(self):
        skipped = 'test_x (a.B) ... skipped \'no user namespace\'\\nOK (skipped=1)\\n'
        done = self.run_gate('goldens', 0, skipped)
        self.assertEqual(done.returncode, 0, done.stdout)
        self.assertIn('no user namespace', done.stdout)
        self.refused('goldens', 0, skipped, Y2_ALL_TESTS='1')

    def test_no_cases_at_all_is_refused(self):
        self.refused('goldens', 0, 'NO TESTS RAN\\n')

    def test_without_y2reborn_beside_it(self):
        (self.root/'Y2Reborn').rmdir()
        self.refused()


if __name__ == '__main__':
    unittest.main()
