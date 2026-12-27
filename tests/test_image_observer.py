"""y2-observer's self-test runs in a stage of its own, and the output waits for it."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

from tests.test_image_dockerfile import stages, text_of

SAID = 'Y2DIAG SELFTEST ARM EABI OK'


def script():
    run = [rest for word, rest in stages()['observer-test'][1] if word == 'RUN']
    assert len(run) == 1
    head, _, body = run[0].partition('\n')
    return head, body


class SelfTest(unittest.TestCase):
    def run_with(self, qemu):
        """The stage's script with a stand-in for qemu-arm: (exit code, stamp, what it ran)."""
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            stamp, asked = root / 'stamp', root / 'asked'
            fake = root / 'qemu-arm'
            fake.write_text(f'#!/bin/sh\necho "$@" > {asked}\n{qemu}\n')
            fake.chmod(0o755)
            done = subprocess.run(
                ['sh', '-c', script()[1].replace('/observer-selftest', str(stamp))],
                env={**os.environ, 'PATH': f'{root}:{os.environ["PATH"]}'}, capture_output=True)
            return (done.returncode, stamp.is_file(),
                    asked.read_text().split() if asked.is_file() else [])

    def test_a_passing_self_test_gives_the_stamp(self):
        code, stamp, asked = self.run_with(f'echo "{SAID}"')
        self.assertEqual((code, stamp), (0, True))
        self.assertEqual(asked, ['-cpu', 'cortex-a7', '/y2-observer', '--selftest'])

    def test_a_failing_self_test_stops_the_step(self):
        for qemu in (f'echo "{SAID}"; exit 1', 'echo other', 'true'):
            with self.subTest(qemu):
                code, stamp, _ = self.run_with(qemu)
                self.assertNotEqual(code, 0)
                self.assertFalse(stamp)

    def test_it_runs_on_the_built_program_without_network_or_devices(self):
        self.assertEqual(stages()['observer-test'][0], 'observer')
        head = script()[0]
        self.assertIn('--network=none', head)
        for more in ('--security', '--device', '--mount'):
            self.assertNotIn(more, head)

    def test_nothing_else_that_was_built_is_started(self):
        runs = [rest for name in stages() for word, rest in stages()[name][1] if word == 'RUN']
        self.assertEqual(len([r for r in runs if re.search(r'\bqemu-', r)]), 1)
        self.assertNotRegex(script()[1], r'reborn|y2-platform|shutdown|poweroff|reboot')

    def test_the_output_waits_for_it(self):
        self.assertIn('--from=observer-test /observer-selftest /checks/observer-selftest',
                      text_of('output'))
