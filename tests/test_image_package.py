"""Packaging runs in a container without a network, outside BuildKit."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

from tools.image import package
from tools.production import source_notice

HELPERS = Path(__file__).resolve().parents[1] / 'tools/image/helpers'


class Command(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.stock, self.export = root / 'stock', root / 'export'
        self.images = root / 'images'
        self.images.mkdir()
        self.stock.mkdir()
        self.export.mkdir()
        self.key = root / 'owner.pub'
        self.key.write_text('ssh-ed25519 AAAA made-up\n')

    def command(self, **changed):
        given = {'image': 'img', 'images': self.images, 'stock': self.stock, 'export': self.export,
                 'public_key': self.key, 'public': False, **changed}
        return package.command(**given)

    def mounts(self, line):
        return [line[i + 1] for i, part in enumerate(line) if part == '--volume']

    def test_no_network_rootless_and_the_stock_firmware_read_only(self):
        line = self.command()
        self.assertEqual(line[:4], ['docker', '--context', 'rootless', 'run'])
        self.assertIn('--network=none', line)
        self.assertIn('--rm', line)
        self.assertEqual(self.mounts(line),
                         [f'{self.images}:/root-images:ro', f'{self.stock}:{self.stock}:ro',
                          f'{self.export}:/export',
                          f'{self.key}:/owner.pub:ro'])
        self.assertEqual(line[-2:], ['--stock', str(self.stock)])

    def test_the_container_is_told_where_the_sources_are(self):
        line = self.command(pages={'Y2Linux': 'https://github.com/someone/Y2Linux', 'Y2Reborn': None})
        given = [line[i + 1] for i, part in enumerate(line) if part == '--env']
        self.assertEqual(given, ['Y2_LINUX_PAGE=https://github.com/someone/Y2Linux'])
        self.assertLess(line.index('--env'), line.index('img'))

    def test_the_public_package_is_given_no_key(self):
        line = self.command(public=True, public_key=None)
        self.assertNotIn('/owner.pub', ' '.join(line))
        self.assertIn('--public', line)

    def test_a_private_package_needs_a_public_key_file(self):
        secret = self.key.with_suffix('')
        secret.write_text('x')
        for key in (None, secret):
            with self.assertRaisesRegex(SystemExit, 'pub'):
                self.command(public_key=key)

    def test_the_export_folder_must_be_empty(self):
        (self.export / 'old').write_text('x')
        with self.assertRaisesRegex(SystemExit, 'empty'):
            self.command()


@unittest.skipUnless(shutil.which('sh') and shutil.which('sha256sum'), 'needs sh and sha256sum')
class RootImages(unittest.TestCase):
    """helpers/root_images.sh: the root's two files come from the output folder, which anybody can write."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.given, self.build = Path(temp.name) / 'given', Path(temp.name) / 'build'
        self.given.mkdir()
        (self.build / 'buildroot').mkdir(parents=True)
        for name in ('rootfs.tar', 'rootfs.ext2'):
            (self.given / name).write_text(name)
        sums = subprocess.run(['sha256sum', 'rootfs.tar', 'rootfs.ext2'], cwd=self.given, text=True,
                              capture_output=True, check=True).stdout
        (self.build / 'root-images.sha256').write_text(sums)

    def run_helper(self):
        return subprocess.run(['sh', str(HELPERS / 'root_images.sh'), str(self.given), str(self.build)],
                              text=True, capture_output=True)

    def test_they_are_laid_out_as_buildroot_does(self):
        done = self.run_helper()
        self.assertEqual(done.returncode, 0, done.stderr)
        images = self.build / 'buildroot/images'
        self.assertEqual((images / 'rootfs.tar').read_text(), 'rootfs.tar')
        self.assertEqual((images / 'rootfs.ext4').readlink(), Path('rootfs.ext2'))
        self.assertEqual((images / 'rootfs.ext4').read_text(), 'rootfs.ext2')

    def test_another_file_or_none_ends_it(self):
        for name in ('rootfs.tar', 'rootfs.ext2'):
            with self.subTest(name):
                kept = (self.given / name).read_text()
                (self.given / name).write_text('other')
                done = self.run_helper()
                self.assertNotEqual(done.returncode, 0)
                self.assertIn(f'{name}: FAILED', done.stdout)
                (self.given / name).unlink()
                done = self.run_helper()
                self.assertNotEqual(done.returncode, 0)
                self.assertIn(f'{name}: not in the output folder', done.stdout)
                (self.given / name).write_text(kept)
        (self.build / 'root-images.sha256').write_text('')
        self.assertNotEqual(self.run_helper().returncode, 0)

    def test_it_needs_no_option_of_gnu_cp(self):
        """These tests also run in the locked userspace, whose cp is BusyBox's. package.py makes Y2ROOT
        sparse itself, whatever this copy is."""
        cp = self.given.parent / 'bin/cp'
        cp.parent.mkdir()
        cp.write_text(f'#!/bin/sh\ncase "$*" in *--*) echo "cp: unrecognized option" >&2; exit 1;; esac\n'
                      f'exec {shutil.which("cp")} "$@"\n')
        cp.chmod(0o755)
        done = subprocess.run(['sh', str(HELPERS / 'root_images.sh'), str(self.given), str(self.build)],
                              text=True, capture_output=True,
                              env={'PATH': f'{cp.parent}:{os.environ["PATH"]}'})
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertRegex((HELPERS.parents[1] / 'production/package.py').read_text(),
                         r"'cp','--sparse=always',.*rootfs\.ext4.*'Y2ROOT\.img'")

    def test_it_runs_before_anything_reads_them(self):
        script = (HELPERS / 'package.sh').read_text()
        self.assertLess(script.index('root_images.sh /root-images $build\n'), script.index('keyroot.py $build'))


@unittest.skipUnless(shutil.which('sh'), 'needs sh')
class StandIns(unittest.TestCase):
    def git(self, *args, commit='c' * 40):
        return subprocess.run(['sh', str(HELPERS / 'package-git'), *args], text=True,
                              capture_output=True, env={'Y2_GIT_COMMIT': commit,
                                                        'PATH': '/usr/bin:/bin'})

    def test_git_answers_the_two_queries_of_packaging(self):
        self.assertEqual(self.git('rev-parse', 'HEAD').stdout, 'c' * 40 + '\n')
        status = self.git('status', '--porcelain')
        self.assertEqual((status.returncode, status.stdout), (0, ''))

    def test_the_source_notice_gets_both_addresses(self):
        with tempfile.TemporaryDirectory() as temp:
            folders = [Path(temp) / name for name in ('Y2Linux', 'Y2Reborn')]
            tools = Path(temp) / 'bin'
            tools.mkdir()
            shutil.copy(HELPERS / 'package-git', tools / 'git')
            (tools / 'git').chmod(0o755)
            for folder in folders:
                folder.mkdir()
            pages = {f'Y2_{name}_PAGE': f'https://github.com/someone/Y2{name.title()}'
                     for name in ('LINUX', 'REBORN')}
            path = f'{tools}:/usr/bin:/bin'
            with mock.patch.dict('os.environ', {'PATH': path, **pages}):
                said = source_notice.notice(source_notice.PUBLIC, *folders, True)
            for page in pages.values():
                self.assertIn(page, said)
            with mock.patch.dict('os.environ', {'PATH': path}):
                self.assertIsNone(source_notice.address(folders[0]))

    def test_git_fails_on_anything_else_and_without_a_commit(self):
        self.assertNotEqual(self.git('log').returncode, 0)
        self.assertNotEqual(self.git('rev-parse', 'HEAD', commit='').returncode, 0)
