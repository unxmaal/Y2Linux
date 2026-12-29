"""How many jobs the image's stages run, and what the root's step must not build again."""
import contextlib
import io
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

from tools.image import build
from tests.test_image_dockerfile import IMAGE, stages, text_of

HELPERS = IMAGE / 'helpers'
BRANCHES = ('small', 'tailscale', 'platform', 'reborn')
CHECKS = ('platform-test', 'reborn-test')


@unittest.skipUnless(shutil.which('sh'), 'needs sh')
class Shares(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.bin = Path(temp.name)

    def share(self, name, processors, jobs='', alone=''):
        nproc = self.bin / 'nproc'
        nproc.write_text(f'#!/bin/sh\necho {processors}\n')
        nproc.chmod(0o755)
        script = HELPERS / ('check_jobs.sh' if name in CHECKS else 'jobs.sh')
        line = ['sh', str(script), name]
        if name in ('kernel', 'kernel-base', 'ffmpeg-host'):
            # Lines of its own step: see Keys.
            found = re.search(r'^jobs=.*(\n(\[|jobs=) .*)+$', text_of(name), re.M)
            self.assertTrue(found, f'{name} does not count its jobs itself')
            line = ['sh', '-c', 'set -eu\n' + found.group() + '\necho $jobs']
        done = subprocess.run(line, capture_output=True, text=True,
                              env={'PATH': f'{self.bin}:/usr/bin:/bin', 'JOBS': jobs,
                                   'ALONE': alone})
        self.assertEqual(done.returncode, 0, done.stderr)
        return int(done.stdout)

    def test_twelve_in_all_on_a_large_machine(self):
        self.assertEqual([self.share(name, 64) for name in ('kernel-base', 'kernel')], [12, 12])
        self.assertEqual([self.share(name, 64) for name in BRANCHES], [1, 1, 2, 3])
        # The fonts' step comes after Tailscale's and has its job.
        self.assertEqual(self.share('fonts', 64), 1)
        self.assertEqual([self.share(name, 64) for name in CHECKS], [3, 2])
        self.assertEqual(self.share('root', 64), 3)

    def test_a_lower_number_lowers_the_checks_too(self):
        self.assertEqual([self.share(name, 64, '6') for name in ('kernel-base', 'kernel')], [6, 6])
        self.assertEqual([self.share(name, 64, '6') for name in BRANCHES], [1, 1, 1, 1])
        self.assertEqual([self.share(name, 64, '6') for name in CHECKS], [1, 1])
        self.assertEqual(self.share('root', 64, '6'), 2)

    def test_a_check_alone_in_its_docker_has_every_processor(self):
        for name in CHECKS:
            self.assertEqual(self.share(name, 4, alone='1'), 4)
            self.assertEqual(self.share(name, 64, alone='1'), 12)

    def test_ffmpeg_leaves_one_to_each_short_check_beside_it(self):
        self.assertEqual(self.share('ffmpeg-host', 64), 9)
        self.assertEqual(self.share('ffmpeg-host', 64, '6'), 3)
        self.assertEqual(self.share('ffmpeg-host', 4), 1)
        self.assertEqual(self.share('ffmpeg-host', 2), 2)
        self.assertEqual(self.share('ffmpeg-host', 4, alone='1'), 4)

    def test_no_more_than_there_are_processors(self):
        for processors in range(6, 13):
            with self.subTest(processors):
                self.assertEqual(self.share('kernel', processors), processors)
                checks = sum(self.share(name, processors) for name in CHECKS)
                self.assertEqual(sum(self.share(name, processors) for name in BRANCHES) + checks,
                                 processors)
                self.assertLessEqual(2 * self.share('root', processors) + checks, processors)

    def test_with_few_processors_every_step_still_runs(self):
        for processors in (1, 2, 3, 4, 5):
            for name in ('root', 'fonts', *BRANCHES, *CHECKS):
                with self.subTest(name, processors=processors):
                    self.assertEqual(self.share(name, processors), 1)
            self.assertEqual(self.share('kernel', processors), processors)

    def test_the_smaller_of_both_counts(self):
        self.assertEqual(self.share('kernel', 4, '6'), 4)
        self.assertEqual(self.share('kernel', 8, '6'), 6)

    def test_an_unknown_stage_is_an_error(self):
        for script in ('jobs.sh', 'check_jobs.sh'):
            self.assertNotEqual(subprocess.run(['sh', str(HELPERS / script), 'x'],
                                               capture_output=True).returncode, 0)


class Keys(unittest.TestCase):
    """A file a stage copies is part of its key, and of every later stage's: who reads which share."""

    def readers(self, name):
        return {stage for stage, (_, words) in stages().items()
                if any(word == 'COPY' and f'helpers/{name}' in rest.split() for word, rest in words)}

    def test_no_share_is_in_the_kernels_key(self):
        self.assertNotIn('jobs.sh', text_of('kernel-base') + text_of('kernel'))
        self.assertNotIn('jobs.sh', text_of('ffmpeg-host'))

    def test_another_share_of_the_checks_builds_nothing_of_ours_again(self):
        self.assertEqual(self.readers('check_jobs.sh'), {'platform-test', 'reborn-test'})
        self.assertEqual(self.readers('jobs.sh'), {'branch', 'rootfs'})


class Stages(unittest.TestCase):
    def test_the_stages_take_their_share_and_are_niced(self):
        for name in ('kernel-base', 'kernel'):
            self.assertIn('nice make -C /src O=/build/kernel -j$jobs ', text_of(name))
        branch = (HELPERS / 'branch.sh').read_text()
        self.assertIn('jobs=$(sh /usr/local/lib/jobs.sh $name)', branch)
        self.assertIn('br() { nice make ', branch)
        self.assertIn('jobs.sh root', text_of('rootfs'))
        self.assertIn('br() { nice make ', text_of('rootfs'))

    def test_the_checks_compile_niced_and_test_at_the_builds_own_priority(self):
        # A niced test gets no processor beside a busy step, and fails on the time it took.
        for name in ('platform-test', 'reborn-test'):
            text = text_of(name)
            self.assertNotIn('renice', text, name)
            self.assertIn('nice -n 10 cargo clippy ', text, name)

    def test_the_lower_number_reaches_every_stage_that_shares(self):
        for name in ('kernel-base', 'kernel', 'small', 'tailscale', 'fonts', 'platform', 'reborn-build', 'rootfs', 'ffmpeg-host', *CHECKS):
            declared = [rest for word, rest in stages()[name][1] if word == 'ARG']
            self.assertTrue(any('JOBS=' in rest.split() for rest in declared), name)


class Option(unittest.TestCase):
    def parsed(self, *more):
        return build.parser().parse_args(['--linux', '.', '--reborn', '.', '--contexts', 'c',
                                          '--out', 'o', *more])

    def test_without_it_the_stages_keys_name_no_number(self):
        self.assertEqual(build.jobs(self.parsed()), {})
        # The default given by hand is the default: no other key.
        self.assertEqual(build.jobs(self.parsed('--jobs', '12')), {})

    def test_the_help_says_what_another_number_costs(self):
        said = ' '.join(build.parser().format_help().split())
        self.assertIn('part of the stages\' keys: another one builds the kernel, our packages and '
                      'the root once more and runs the checks again', said)
        self.assertNotIn('always run 6', said)

    def test_a_lower_number_is_given_to_the_stages(self):
        self.assertEqual(build.jobs(self.parsed('--jobs', '6')), {'JOBS': '6'})

    def test_more_than_twelve_or_less_than_one_for_each_step_is_refused(self):
        # Six steps run side by side, and each has at least one.
        for value in ('0', '5', '13', '-1', 'x'):
            said = io.StringIO()
            with self.subTest(value), self.assertRaises(SystemExit), \
                    contextlib.redirect_stderr(said):
                self.parsed('--jobs', value)
            self.assertIn('from 6 to 12: six steps run side by side, each with one job at least',
                          ' '.join(said.getvalue().split()))


class Branch(unittest.TestCase):
    def test_buildroot_is_started_once_for_a_package(self):
        # Reading its makefiles takes a quarter of a minute each time.
        text = (HELPERS / 'branch.sh').read_text()
        loop = text[text.index('for p in "$@"; do\n'):]
        loop = loop[:loop.index('\ndone')]
        self.assertEqual(len(re.findall(r'^\s*(?:run|br)\b|\$\(br\b', loop, re.M)), 1, loop)
        self.assertIn('printvars VARS=', loop)


class Again(unittest.TestCase):
    """Buildroot compares file times: a context's file has its commit's time, whatever it holds."""

    def test_the_root_keeps_the_fragment_busybox_was_built_with(self):
        self.assertIn('buildroot/board/y2/busybox.fragment', text_of('third-plan'))
        copies = [rest for word, rest in stages()['rootfs'][1]
                  if word == 'COPY' and 'buildroot/board' in rest]
        self.assertEqual(len(copies), 1)
        self.assertIn('--exclude=**/busybox.fragment', copies[0].split())

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_a_package_built_again_fails_the_step(self):
        text = text_of('rootfs')
        found = re.search(r'^again=.*?^fi$', text, re.M | re.S)
        self.assertTrue(found, 'no check')
        for built, code in (('Copying\nFinalizing\n', 0), ('Copying\nbusybox\n', 1),
                            ('Copying\nreborn\n', 1), ('y2-platform\n', 1)):
            with self.subTest(built), tempfile.TemporaryDirectory() as folder:
                logs = Path(folder) / 'logs'
                logs.mkdir()
                (logs / 'third.built').write_text('busybox\nzlib\n')
                (logs / 'rootfs.built').write_text(built)
                done = subprocess.run(['sh', '-c', 'set -eu\n' + found.group()], text=True,
                                      env={'OUT': folder, 'PATH': '/usr/bin:/bin'},
                                      capture_output=True)
                self.assertEqual(done.returncode, code, done.stderr)
                if code:
                    self.assertIn(built.split()[-1], done.stdout)


if __name__ == '__main__':
    unittest.main()
