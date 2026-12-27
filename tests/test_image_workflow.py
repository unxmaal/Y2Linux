"""The weekly run of the image build's checks on GitHub, .github/workflows/image-stages.yml, read as text."""
import ast
from pathlib import Path
import re
import shlex
import unittest

from tools.image import build

ROOT = Path(__file__).resolve().parents[1]
FILE = ROOT / '.github/workflows/image-stages.yml'


def text():
    """The file without its comments ('uses:' lines keep theirs, which name the version)."""
    lines = FILE.read_text().splitlines()
    return '\n'.join(line for line in lines if not line.lstrip().startswith('#')) + '\n'


def block(key, source):
    """The indented lines below the top-level key; '' if it has none."""
    return re.search(rf'^{key}:\n((?:(?: .*)?\n)*)', source, re.M)[1]


def jobs():
    """{name: text} of each job."""
    parts = re.split(r'^  ([\w-]+):\n', block('jobs', text()), flags=re.M)
    return dict(zip(parts[1::2], parts[2::2]))


def builds(job):
    """The arguments of each build.py call of a job, as build.py reads them."""
    joined = job.replace('\\\n', ' ')
    calls = [shlex.split(line) for line in joined.splitlines() if 'tools/image/build.py' in line]
    return [build.parser().parse_args(call[call.index('Y2Linux/tools/image/build.py') + 1:]) for call in calls]


class Workflow(unittest.TestCase):
    def setUp(self):
        self.assertTrue(FILE.is_file(), f'{FILE.name} is missing')

    def test_it_starts_weekly_or_by_hand_and_for_no_change(self):
        lines = block('on', text())
        self.assertEqual(re.findall(r'^  (\w+):', lines, re.M), ['schedule', 'workflow_dispatch'])
        times = re.findall(r"cron: '(.*)'", lines)
        self.assertEqual(len(times), 1)
        self.assertRegex(times[0], r'^\d+ \d+ \* \* [0-6]$')

    def test_it_may_only_read_and_knows_no_secret(self):
        self.assertEqual(re.findall(r'^( *)permissions:(.*)$', text(), re.M), [('', '')])
        self.assertEqual(block('permissions', text()).split(), ['contents:', 'read'])
        self.assertNotRegex(text(), r'(?i)secrets|token|_KEY|password')

    def test_every_action_is_a_pinned_checkout(self):
        used = re.findall(r'uses: (.*)$', text(), re.M)
        self.assertEqual(len(used), 4)
        for action in used:
            self.assertRegex(action, r'^actions/checkout@[0-9a-f]{40} # v\d+\.\d+\.\d+$')

    def test_nothing_is_kept_or_sent(self):
        self.assertNotRegex(text(), r'(?i)upload|cache-to|cache-from|--push|docker (push|login)|actions/cache|release')

    def test_both_jobs_end_in_an_hour_and_read_reborns_main(self):
        self.assertEqual(len(jobs()), 2)
        for name, job in jobs().items():
            with self.subTest(name):
                self.assertIn('    timeout-minutes: 60\n', job)
                self.assertNotIn('needs:', job)
                self.assertRegex(job, r"repository: \$\{\{ format\('\{0\}/Y2Reborn', github\.repository_owner\) \}\}\n"
                                      r' +ref: main\n +path: Y2Reborn\n')

    def test_the_two_jobs_run_every_check_that_needs_no_buildroot(self):
        self.assertEqual([[call.target for call in builds(job)] for job in jobs().values()],
                         [['quality-test', 'platform-test'], ['reborn-test']])
        self.assertEqual(set(build.CHECKS), {'quality-test', 'platform-test', 'reborn-test'})
        for call in (call for job in jobs().values() for call in builds(job)):
            self.assertEqual(call.docker_context, 'default')
            self.assertLess(call.stop_free_gb, call.min_free_gb)

    def test_the_downloads_are_fetched_by_what_checks_their_hash(self):
        first, second = jobs().values()
        self.assertNotRegex(text(), r'curl|wget|https?://')
        self.assertNotIn('buildroot-dl', first)
        self.assertIn('Y2Linux/tools/development/test-fonts.py "$RUNNER_TEMP/cache/buildroot-dl/y2-font-noto-all"', second)
        program = re.search(r"python3 -c '(.*?)'", second)[1]
        self.assertIn('ffmpeg9.ensure_archive(', program)
        ast.parse(program)


if __name__ == '__main__':
    unittest.main()
