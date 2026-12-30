"""The script that runs the image build: its arguments and what it refuses."""
import contextlib
import io
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from tests.test_image_contexts import commit, git
from tools.image import build, contexts

PROJECT = Path(__file__).resolve().parents[1]
LOCK = {'source_date_epoch': 7, 'build_user': 'u', 'build_host': 'h', 'base_archives': [
    {'name': 'linux-6.1.tar.xz', 'sha256': 'ab' * 32, 'destination': 'sources'}]}


TARGETS = ['quality-test', 'kernel-out', 'early', 'output']


@unittest.skipUnless(shutil.which('git'), 'needs git')
class Arguments(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.linux, self.reborn = root / 'linux', root / 'reborn'
        self.head = commit(self.linux, {
            'tools/build/inputs.lock.json': json.dumps(LOCK),
            'buildroot/inputs.lock.json': json.dumps({'version': '2026.08',
                                                      'source_date_epoch': 9}),
            'tools/production/release.json': json.dumps({'rootfs_version': 'x.7'}),
            'platform/a': 'a\n'})
        git(self.linux, 'tag', '-a', 'v1', '-m', 'v1')
        self.other = commit(self.reborn, {'Cargo.toml': 'x\n'})

    def arguments(self):
        return build.arguments(self.linux, self.head, self.reborn, self.other)

    def test_arguments_come_from_the_commits(self):
        (self.linux / 'tools/production/release.json').write_text('{"build_id": "dirty"}')
        found = self.arguments()
        self.assertEqual(found['GIT_COMMIT'], self.head)
        self.assertEqual(found['GIT_TIME'], '1800000000')
        self.assertEqual(found['GIT_DESCRIBE'], 'v1')
        self.assertEqual(found['PLATFORM_TREE'],
                         git(self.linux, 'rev-parse', 'HEAD:platform')[:12])
        self.assertEqual(found['REBORN_COMMIT'], self.other)
        self.assertEqual(found['BUILD_ID'], 'Y2LINUX-REBORN-PREMIUM-07')
        self.assertEqual(found['SOURCE_DATE_EPOCH'], '9')
        self.assertEqual(found['KERNEL_EPOCH'], '7')
        self.assertEqual(found['LINUX_SHA256'], 'ab' * 32)


class Command(unittest.TestCase):
    def test_docker_is_the_rootless_one(self):
        command = build.command(Path('/c'), 'output', {'A': '1'}, {'env': Path('/e')}, None)
        self.assertEqual(command[:4], ['docker', '--context', 'rootless', 'build'])
        self.assertIn('env=/e', command)
        self.assertIn('A=1', command)

    def test_another_docker_is_for_a_check_only(self):
        for target in ([], ['--target', 'rootfs']):
            with self.assertRaisesRegex(SystemExit, 'one of the checks'), \
                    contextlib.redirect_stderr(io.StringIO()):
                build.main(['--linux', '.', '--reborn', '.', '--contexts', '/nonexistent/c',
                            '--out', '/nonexistent/o', '--docker-context', 'default', *target])

    def test_too_little_free_disk_starts_nothing(self):
        with mock.patch.object(build.subprocess, 'Popen') as started, \
                mock.patch.object(contexts, 'make') as made, \
                self.assertRaisesRegex(SystemExit, 'free'):
            build.main(['--linux', '.', '--reborn', '.', '--contexts', '/nonexistent/c',
                        '--out', '/nonexistent/o', '--min-free-gb', '1000000000'])
        started.assert_not_called()
        made.assert_not_called()


@unittest.skipUnless(shutil.which('git'), 'needs git')
class Main(unittest.TestCase):
    """main() up to the docker commands, which are recorded and not run."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.repo = self.root / 'repo'
        self.first = commit(self.repo, {
            'tools/build/inputs.lock.json': json.dumps(LOCK),
            'buildroot/inputs.lock.json': json.dumps({'version': '1', 'source_date_epoch': 9}),
            'tools/production/release.json': json.dumps({'rootfs_version': 'x.7'}),
            'tools/build/rust-toolchain.lock.json': json.dumps({'version': '1.2.3', 'packages': []}),
            'rust-toolchain.toml': '[toolchain]\nchannel = "1.2.3"\n',
            'tools/image/Dockerfile': 'x\n', 'platform/a': 'a\n'})
        git(self.repo, 'tag', '-a', 'v1', '-m', 'v1')
        self.lines = []
        self.asked = mock.Mock()

    def run_main(self, *more, moving=False, watching=True):
        def export(repo, at, paths, dest, strip=''):
            if moving:
                commit(self.repo, {'platform/a': str(dest)})
        patches = (mock.patch.object(build, 'HERE', self.repo),
                   mock.patch.object(build, 'watch', lambda line, *_, **__: self.lines.append(line)),
                   mock.patch.object(build, 'host_folders', lambda *_: dict.fromkeys(
                       ('downloads', 'dl', 'env', 'rust'), self.root)),
                   mock.patch.object(contexts, 'export', export),
                   mock.patch.object(build.archives, 'check', self.asked))
        for patch in patches if watching else (patches[0], *patches[2:]):
            patch.start()
            self.addCleanup(patch.stop)
        with contextlib.redirect_stdout(io.StringIO()):
            build.main(['--linux', str(self.repo), '--reborn', str(self.repo), '--contexts',
                        str(self.root / 'ctx'), '--out', str(self.root / 'out'),
                        '--min-free-gb', '0', *more])

    def test_quality_comes_first_and_alone_and_the_long_checks_beside_the_build(self):
        self.run_main()
        self.assertEqual([line[line.index('--target') + 1] for line in self.lines], TARGETS)

    def test_a_missing_archive_stops_the_build_before_docker(self):
        self.asked.side_effect = contexts.Refused('x/y.tar: missing')
        for more in ([], ['--target', 'rootfs'], ['--public']):
            self.asked.reset_mock()
            with self.subTest(more), self.assertRaisesRegex(SystemExit, 'refused: x/y.tar: missing'):
                self.run_main(*more)
            self.assertEqual(self.lines, [])
            made = self.root / 'ctx'
            self.asked.assert_called_once_with(made / 'proj', made / 'reborn', self.root, self.root, made)

    def test_a_step_that_builds_no_package_does_not_ask_for_archives(self):
        for target in (*build.CHECKS, 'kernel-out'):
            self.run_main('--target', target)
        self.asked.assert_not_called()

    def test_each_image_can_have_an_update_sequence_of_its_own(self):
        def number(*more):
            self.lines.clear()
            self.run_main(*more)
            line = self.lines[-1]
            return next(value for value in line if value.startswith('IMAGE_NUMBER='))
        self.assertEqual(number(), 'IMAGE_NUMBER=0')
        self.assertEqual(number('--image-number', '7'), 'IMAGE_NUMBER=7')
        for wrong in ('100', '-1', 'x', '1.5'):
            with self.subTest(wrong), self.assertRaises(SystemExit), \
                    contextlib.redirect_stderr(io.StringIO()):
                self.run_main('--image-number', wrong)

    def test_the_image_number_raises_the_sequence_the_player_compares(self):
        project = self.root / 'versions'
        for path, content in {'.cache/sources/linux-6.18/Makefile': 'VERSION = 6\nPATCHLEVEL = 18\nSUBLEVEL = 1\n',
                              'kernel/config/production.config': 'CONFIG_LOCALVERSION="-y2"\n',
                              'tools/production/release.json': '{"update_sequence": 23100}',
                              'Cargo.toml': '[workspace.package]\nversion = "1.0"\n'}.items():
            (project / path).parent.mkdir(parents=True, exist_ok=True)
            (project / path).write_text(content)
        shutil.copy(PROJECT / 'tools/production/application.py', project / 'tools/production')
        for number in (0, 7):
            subprocess.run([sys.executable, PROJECT / 'tools/image/helpers/versions.py', project, project,
                            project / 'v.json', '1' * 40, '2' * 40, str(number), 'public'], check=True)
            versions = json.loads((project / 'v.json').read_text())
            self.assertEqual((versions['update_sequence'], versions['edition']), (23100 + number, 'public'))

    def test_another_folder_or_name_does_not_change_what_the_cache_goes_by(self):
        def keys(*more):
            self.lines.clear()
            self.run_main(*more)
            return [[line[at + 1] for at, word in enumerate(line) if word == '--build-arg']
                    for line in self.lines]
        self.assertEqual(keys('--contexts', str(self.root / 'c2'), '--out', str(self.root / 'o2')),
                         keys())
        for option in ('--work', '--name'):
            with self.subTest(option), self.assertRaises(SystemExit), \
                    contextlib.redirect_stderr(io.StringIO()):
                self.run_main(option, '/x')

    def test_fresh_tests_get_a_value_not_used_before(self):
        def values():
            found = [[a for a in line if a.startswith('TEST_RUN=')] for line in self.lines]
            self.lines.clear()
            self.assertEqual(len(found), len(TARGETS))
            # One run, one value: a later target must not run a check a second time.
            self.assertEqual(len(set(map(tuple, found))), 1)
            (self.root / 'out').exists() and shutil.rmtree(self.root / 'out')
            return found[0]
        self.run_main()
        self.assertEqual(values(), [])
        self.run_main('--fresh-tests')
        first = values()
        self.run_main('--fresh-tests')
        second = values()
        self.assertEqual([len(first), len(second)], [1, 1])
        self.assertNotEqual(first, second)
        self.assertNotEqual(first, ['TEST_RUN='])

    def test_without_the_option_a_check_is_built_as_ever(self):
        self.run_main('--target', 'quality-test')
        line, = self.lines
        self.assertEqual(line[:4], ['docker', '--context', 'rootless', 'build'])
        self.assertNotIn('ALONE=1', line)
        for name in ('downloads', 'dl', 'env', 'rust'):
            self.assertIn(f'{name}={self.root}', line)
        self.assertIn(f'type=local,dest={self.root / "out"}', line)
        defaults = build.parser().parse_args(['--linux', 'l', '--reborn', 'r', '--contexts', 'c',
                                              '--out', 'o'])
        self.assertEqual((defaults.min_free_gb, defaults.stop_free_gb, defaults.cache,
                          defaults.rust_cache), (12, 8, None, None))

    def in_another_docker(self, target):
        for name in ('rust-dist/1.2.3', 'buildroot-dl'):
            (self.root / 'cache' / name).mkdir(parents=True)
        with contextlib.redirect_stderr(io.StringIO()):
            self.run_main('--target', target, '--docker-context', 'default',
                          '--cache', str(self.root / 'cache'))
        line, = self.lines
        self.assertEqual(line[:4], ['docker', '--context', 'default', 'build'])
        self.assertIn('type=cacheonly', line)
        # Nothing runs beside it there.
        self.assertIn('ALONE=1', line)
        named = dict(line[at + 1].split('=', 1) for at, word in enumerate(line)
                     if word == '--build-context')
        none = self.root / 'ctx/none'
        self.assertEqual(list(none.iterdir()), [])
        self.assertEqual(set(named), {'proj', 'reborn', 'downloads', 'dl', 'env', 'apks',
                                      'rust-dist'})
        return {name for name, path in named.items() if path == str(none)}, named

    def test_quality_in_another_docker_is_given_no_host_folder(self):
        empty, _ = self.in_another_docker('quality-test')
        self.assertEqual(empty, {'downloads', 'dl', 'env', 'apks', 'rust-dist'})

    def test_the_platforms_check_in_another_docker_is_given_rust(self):
        empty, named = self.in_another_docker('platform-test')
        self.assertEqual(empty, {'downloads', 'dl', 'env', 'apks'})
        self.assertEqual(named['rust-dist'], str(self.root / 'cache/rust-dist/1.2.3'))

    def test_reborns_check_in_another_docker_is_given_rust_and_the_downloads(self):
        empty, named = self.in_another_docker('reborn-test')
        self.assertEqual(empty, {'downloads', 'env', 'apks'})
        self.assertEqual(named['dl'], str(self.root / 'cache/buildroot-dl'))

    def test_contexts_of_another_commit_are_not_reused(self):
        self.run_main()
        self.run_main('--reuse-contexts')
        self.assertEqual(len(self.lines), 2 * len(TARGETS))
        commit(self.repo, {'platform/a': 'b\n'})
        with self.assertRaisesRegex(SystemExit, 'other commits'):
            self.run_main('--reuse-contexts')
        self.assertEqual(len(self.lines), 2 * len(TARGETS))

    def test_a_commit_made_meanwhile_does_not_name_the_build(self):
        self.run_main(moving=True)
        self.assertNotEqual(git(self.repo, 'rev-parse', 'HEAD'), self.first)
        for line in self.lines:
            self.assertIn(f'GIT_COMMIT={self.first}', line)
            self.assertIn(f'REBORN_COMMIT={self.first}', line)

    def test_other_build_files_than_the_images_are_refused_unless_they_are_named(self):
        fixed = commit(self.repo, {'tools/image/Dockerfile': 'fixed\n'})
        self.run_main('--linux-commit', fixed)
        git(self.repo, 'checkout', '-q', self.first)
        self.lines.clear()
        with self.assertRaises(SystemExit) as refused:
            self.run_main('--linux-commit', fixed)
        for word in (self.first[:12], fixed[:12], '--builder-commit'):
            self.assertIn(word, str(refused.exception))
        self.assertEqual(self.lines, [])
        self.asked.assert_called_once()
        for named in (self.first, fixed, 'HEAD'):
            self.lines.clear()
            self.run_main('--linux-commit', fixed, '--builder-commit', named)
            self.assertEqual(len(self.lines), len(TARGETS))

    def test_a_commit_with_the_same_build_files_needs_no_name(self):
        other = commit(self.repo, {'platform/a': 'b\n'})
        git(self.repo, 'checkout', '-q', self.first)
        self.run_main('--linux-commit', other)
        self.assertEqual(len(self.lines), len(TARGETS))

    def test_an_image_commit_from_before_the_build_files_needs_a_name(self):
        git(self.repo, 'rm', '-q', '-r', 'tools/image')
        old = commit(self.repo, {'platform/a': 'c\n'})
        git(self.repo, 'checkout', '-q', self.first)
        with self.assertRaisesRegex(SystemExit, '--builder-commit'):
            self.run_main('--linux-commit', old)
        self.assertEqual(self.lines, [])

    def test_a_public_package_without_an_address_is_refused_before_anything_is_built(self):
        stock = self.root / 'stock'
        stock.mkdir()
        with self.assertRaisesRegex(SystemExit, 'names its source'):
            self.run_main('--public', '--package', str(self.root / 'package'),
                          '--stock', str(stock))
        self.assertEqual(self.lines, [])

    def test_the_packaging_image_is_loaded_without_compression(self):
        # Written, read once and removed: compressing took longer than all of its copies.
        line = build.command(Path('/c'), 'package', {}, {}, None, 'y2-package:x')
        self.assertEqual(line[-2:], ['--output', 'type=docker,name=y2-package:x,compression=uncompressed'])

    def test_a_package_needs_the_whole_build(self):
        with self.assertRaisesRegex(SystemExit, '--package needs the whole build'):
            self.run_main('--target', 'rootfs', '--package', str(self.root / 'package'))
        self.assertEqual(self.lines, [])

    def test_a_failed_check_ends_the_build_and_nothing_is_packaged(self):
        (self.root / 'stock').mkdir()
        (self.root / 'owner.pub').write_text('made up\n')
        ended = []
        def failing(line, *_, **__):
            target = line[line.index('--target') + 1]
            ended.append(target)
            if target.startswith('output'):
                raise SystemExit(1)
        with mock.patch.object(build, 'watch', failing), \
                mock.patch.object(build, 'packaged') as packaged, \
                self.assertRaises(SystemExit):
            self.run_main('--package', str(self.root / 'package'), '--stock',
                          str(self.root / 'stock'), '--public-key', str(self.root / 'owner.pub'),
                          watching=False)
        self.assertEqual(ended, [*TARGETS[:-1], 'output-and-package'])
        packaged.assert_not_called()

    def test_a_filled_output_folder_is_refused(self):
        (self.root / 'out').mkdir()
        self.run_main()
        (self.root / 'out/old.ko').write_text('x')
        with self.assertRaisesRegex(SystemExit, 'not empty'):
            self.run_main()
        self.assertEqual(len(self.lines), len(TARGETS))
        self.assertTrue((self.root / 'out/old.ko').exists())


class Failure(unittest.TestCase):
    """The last lines name the step that ended the build: beside others it is hard to find."""

    def watched(self, said, code):
        script = f'import sys; sys.stderr.write({said!r}); raise SystemExit({code})'
        shown = io.StringIO()
        with contextlib.redirect_stderr(shown), contextlib.redirect_stdout(shown):
            try:
                build.watch([sys.executable, '-c', script], '/', 0, named=True)
                ended = None
            except SystemExit as error:
                ended = error.code
        return ended, shown.getvalue()

    def test_a_failed_check_is_named_last(self):
        said = ('#24 1.0 a line\n#30 CANCELED\n------\n > [platform-test 4/4] RUN --network=none:\n'
                '1.0 a line\n------\nERROR: failed to solve: exit code: 1\n')
        ended, shown = self.watched(said, 1)
        self.assertEqual(ended, 1)
        self.assertTrue(shown.startswith(said), shown)
        self.assertEqual(shown[len(said):], 'FAILED: platform-test (a check). Nothing was exported.\n')

    def test_another_step_is_not_called_a_check(self):
        for name in ('rootfs 12/12', 'reborn-build  5/12'):
            ended, shown = self.watched(f' > [{name}] RUN x:\n', 1)
            self.assertTrue(shown.endswith(f'FAILED: {name.split()[0]}. Nothing was exported.\n'), shown)

    def test_a_failure_outside_every_step_and_a_pass_name_none(self):
        self.assertEqual(self.watched('ERROR: no daemon\n', 1), (1, 'ERROR: no daemon\n'))
        self.assertEqual(self.watched('#1 DONE\n', 0), (None, '#1 DONE\n'))
