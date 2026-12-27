"""tests/platform_golden.py runs the recorded cases side by side, in processes: comparing them is Python's own work."""
import os
from pathlib import Path
import sys
import time
import unittest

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


if __name__ == '__main__':
    unittest.main()
