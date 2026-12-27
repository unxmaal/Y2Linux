"""The script that runs the image build: its arguments and what it refuses."""
import contextlib
import io
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

from tests.test_image_contexts import commit, git
from tools.image import build, contexts

LOCK = {'source_date_epoch': 7, 'build_user': 'u', 'build_host': 'h', 'base_archives': [
    {'name': 'linux-6.1.tar.xz', 'sha256': 'ab' * 32, 'destination': 'sources'}]}


TARGETS = ['kernel-out', 'kernel-check', 'quality-test', 'platform-test', 'reborn-test',
           'root-test', 'output']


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
        self.root = Path(temp.name)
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

    def run_main(self, *more, moving=False):
        def export(repo, at, paths, dest, strip=''):
            if moving:
                commit(self.repo, {'platform/a': str(dest)})
        patches = (mock.patch.object(build, 'HERE', self.repo),
                   mock.patch.object(build, 'watch', lambda line, *_, **__: self.lines.append(line)),
                   mock.patch.object(build, 'host_folders', lambda *_: dict.fromkeys(
                       ('downloads', 'dl', 'env', 'rust'), self.root)),
                   mock.patch.object(contexts, 'export', export))
        for patch in patches:
            patch.start()
            self.addCleanup(patch.stop)
        with contextlib.redirect_stdout(io.StringIO()):
            build.main(['--linux', str(self.repo), '--reborn', str(self.repo), '--contexts',
                        str(self.root / 'ctx'), '--out', str(self.root / 'out'),
                        '--min-free-gb', '0', *more])

    def test_the_checks_are_built_one_after_the_other_and_the_cheap_ones_first(self):
        self.run_main()
        self.assertEqual([line[line.index('--target') + 1] for line in self.lines], TARGETS)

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

    def test_a_public_package_without_an_address_is_refused_before_anything_is_built(self):
        stock = self.root / 'stock'
        stock.mkdir()
        with self.assertRaisesRegex(SystemExit, 'names its source'):
            self.run_main('--public', '--package', str(self.root / 'package'),
                          '--stock', str(stock))
        self.assertEqual(self.lines, [])

    def test_a_filled_output_folder_is_refused(self):
        (self.root / 'out').mkdir()
        self.run_main()
        (self.root / 'out/old.ko').write_text('x')
        with self.assertRaisesRegex(SystemExit, 'not empty'):
            self.run_main()
        self.assertEqual(len(self.lines), len(TARGETS))
        self.assertTrue((self.root / 'out/old.ko').exists())
