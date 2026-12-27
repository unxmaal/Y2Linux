"""tests/platform_golden.py runs the recorded cases side by side, in processes: comparing them is Python's own work."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import platform_golden  # noqa: E402


class RunAll(unittest.TestCase):
    def test_every_job_answers_under_its_own_key(self):
        found = platform_golden.run_all([(('group', str(n)), lambda n=n: {'n': n}) for n in range(40)])
        self.assertEqual(found, {('group', str(n)): {'n': n} for n in range(40)})

    def test_the_jobs_run_in_other_processes(self):
        def work():
            time.sleep(.05)
            return os.getpid()
        pids = set(platform_golden.run_all([(n, work) for n in range(8)], workers=2).values())
        self.assertNotIn(os.getpid(), pids)
        self.assertEqual(len(pids), 2)

    def test_no_more_of_them_than_processors_it_may_use(self):
        before = os.sched_getaffinity(0)
        self.addCleanup(os.sched_setaffinity, 0, before)
        os.sched_setaffinity(0, {min(before)})

        def work():
            time.sleep(.05)
            return os.getpid()
        self.assertEqual(len(set(platform_golden.run_all([(n, work) for n in range(6)]).values())), 1)

    def test_an_exception_is_the_jobs_answer(self):
        class Odd(Exception):  # cannot be sent between processes as it is
            def __init__(self, one, two):
                super().__init__(one + two)

        def wrong():
            raise Odd('no ', 'luck')
        found = platform_golden.run_all([('a', wrong), ('b', lambda: 1)])
        self.assertEqual(found['b'], 1)
        self.assertIsInstance(found['a'], Exception)
        self.assertIn('no luck', str(found['a']))

    def test_a_process_that_dies_is_no_pass(self):
        here = os.getpid()

        def dies():
            if os.getpid() != here:
                os._exit(0)
        with self.assertRaises(Exception):
            platform_golden.run_all([('a', dies), ('b', lambda: 1)])


class Counted(unittest.TestCase):
    """Every golden on disk was compared with a run, or is left out by name."""
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        goldens = Path(folder.name)
        for name in ('a', 'b', 'c'):
            (goldens/'group').mkdir(exist_ok=True)
            (goldens/'group'/f'{name}.json').write_text('{"n": 1}')
        for target, value in (('GOLDENS', goldens), ('REPOSITORY', goldens), ('COMPARED', set())):
            patch = mock.patch.object(platform_golden, target, value)
            patch.start()
            self.addCleanup(patch.stop)

    def compare(self, *names, result=None):
        platform_golden.check_all(self, [(('group', name), lambda: result or {'n': 1}) for name in names])

    def test_all_compared(self):
        self.compare('a', 'b', 'c')
        self.assertEqual(platform_golden.counted(), ('3 of 3 recorded cases compared', []))

    def test_a_lost_case_is_named(self):
        self.compare('a', 'c')
        self.assertEqual(platform_golden.counted(), ('2 of 3 recorded cases compared', ['group/b: not compared']))

    def test_a_case_whose_run_failed_was_not_compared(self):
        def wrong():
            raise ValueError('no run')
        result = unittest.TestResult()

        class One(unittest.TestCase):
            def runTest(case):
                platform_golden.check_all(case, [(('group', 'a'), wrong), (('group', 'b'), lambda: {'n': 1})])
        One().run(result)
        self.assertFalse(result.wasSuccessful())
        self.assertEqual(platform_golden.counted()[0], '1 of 3 recorded cases compared')

    def test_one_left_out_is_named_and_may_not_run(self):
        self.compare('a', 'b')
        self.assertEqual(platform_golden.counted(['group/c']),
                         ('2 of 3 recorded cases compared, left out by name: group/c', []))
        self.assertEqual(platform_golden.counted(['group/b', 'group/c'])[1], ['group/b: left out, but it ran'])
        self.assertEqual(platform_golden.counted(['group/c', 'group/d'])[1], ['group/d: left out, but there is no such golden'])

    def test_the_runner_fails_when_nothing_was_compared(self):
        # Without the host build every module skips its cases and unittest says OK.
        tests = Path(__file__).resolve().parent
        done = subprocess.run([sys.executable, str(tests/'platform_recorded.py')], cwd=tests.parent, text=True,
                              env={'PATH': os.environ['PATH']}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.assertEqual(done.returncode, 1, done.stdout[-400:])
        self.assertRegex(done.stdout, r'\n0 of \d{4} recorded cases compared\n')


if __name__ == '__main__':
    unittest.main()
