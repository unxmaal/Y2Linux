"""The build contexts hold committed files of the given commits, and nothing else."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import unittest

from tools.image import contexts

SECRETS = ('lastfm-api.json', 'report-upload.json')
RADIO = ('WIFI_RAM_CODE_MT6582', 'WMT_SOC.cfg', 'mt6572_82_patch_e1_0_hdr.bin',
         'mt6572_82_patch_e1_1_hdr.bin', 'modem_1_2g_n.img', 'mt6627_fm_v1_patch.bin',
         'mt6627_fm_v1_coeff.bin')


def git(repo, *args):
    env = dict(os.environ, GIT_AUTHOR_DATE='1800000000 +0000',
               GIT_COMMITTER_DATE='1800000000 +0000', GIT_CONFIG_GLOBAL=os.devnull,
               GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t', GIT_COMMITTER_NAME='t',
               GIT_COMMITTER_EMAIL='t@t')
    return subprocess.run(['git', '-C', str(repo), *args], env=env, check=True,
                          capture_output=True, text=True).stdout.strip()


def commit(repo, files):
    """Write files (name: text) into repo, commit them, give the commit."""
    if not (repo / '.git').exists():
        repo.mkdir(parents=True, exist_ok=True)
        git(repo, 'init', '-q')
    for name, text in files.items():
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    git(repo, 'add', '--', *files)
    git(repo, 'commit', '-q', '-m', 'c')
    return git(repo, 'rev-parse', 'HEAD')


def listing(folder):
    """Every entry below folder: name, mode, time and bytes or link."""
    out = {}
    for path in sorted(folder.rglob('*')):
        info = path.lstat()
        if stat.S_ISLNK(info.st_mode):
            body = os.readlink(path)
        else:
            body = None if path.is_dir() else path.read_bytes()
        # A link's own mode follows the umask on macOS and means nothing.
        mode = None if path.is_symlink() else info.st_mode
        out[str(path.relative_to(folder))] = (mode, int(info.st_mtime), body)
    return out


@unittest.skipUnless(shutil.which('git'), 'needs git')
class Export(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.repo = self.root / 'repo'
        self.head = commit(self.repo, {'a/one': 'one\n', 'a/run.sh': '#!/bin/sh\n', 'b': 'b\n'})
        (self.repo / 'a/run.sh').chmod(0o755)
        (self.repo / 'a/link').symlink_to('one')
        git(self.repo, 'add', '--', 'a/run.sh', 'a/link')
        git(self.repo, 'commit', '-q', '-m', 'd')
        self.head = git(self.repo, 'rev-parse', 'HEAD')

    def export(self, name, paths=('a', 'b')):
        dest = self.root / name
        contexts.export(self.repo, self.head, paths, dest)
        return dest

    def test_another_content_of_the_same_size_has_another_time(self):
        """BuildKit takes a file for unchanged when its size and time are, and then keeps the old bytes.
        A rebase gives several commits one second."""
        def times(name):
            return {p.name: p.lstat().st_mtime_ns for p in (self.export(name) / 'a').iterdir()}
        before = times('before')
        second = git(self.repo, 'show', '-s', '--format=%ct', self.head)
        self.head = commit(self.repo, {'a/one': 'two\n'})
        self.assertEqual(git(self.repo, 'show', '-s', '--format=%ct', self.head), second)
        after = times('after')
        self.assertNotEqual(before['one'], after['one'])
        self.assertEqual(before['run.sh'], after['run.sh'])
        for time in (*before.values(), *after.values()):
            self.assertEqual(time // 10**9, int(second))

    def test_uncommitted_change_stays_out(self):
        (self.repo / 'a/one').write_text('changed\n')
        self.assertEqual((self.export('out') / 'a/one').read_text(), 'one\n')

    def test_untracked_file_stays_out(self):
        (self.repo / 'a/new').write_text('new\n')
        self.assertFalse((self.export('out') / 'a/new').exists())

    def test_missing_listed_path_is_an_error(self):
        with self.assertRaisesRegex(contexts.Refused, 'gone/file'):
            self.export('out', ('a', 'gone/file'))

    def test_same_commit_gives_same_bytes_modes_and_times(self):
        first = listing(self.export('first'))
        os.utime(self.repo / 'b', (5, 5))
        old = os.umask(0o077)
        try:
            second = listing(self.export('second'))
        finally:
            os.umask(old)
        self.assertEqual(first, second)
        self.assertEqual(stat.S_IMODE(first['a'][0]), 0o755)
        self.assertEqual(stat.S_IMODE(first['b'][0]), 0o644)
        self.assertEqual(stat.S_IMODE(first['a/run.sh'][0]), 0o755)
        self.assertEqual(first['a/link'][2], 'one')
        self.assertEqual({entry[1] for entry in first.values()}, {1800000000})

    def test_owner_key_names_are_refused(self):
        for name in SECRETS:
            with self.subTest(name):
                self.head = commit(self.repo, {f'a/{name}': '{}\n'})
                with self.assertRaisesRegex(contexts.Refused, name):
                    self.export(name + '.out')
                git(self.repo, 'rm', '-q', f'a/{name}')

    def test_radio_file_names_are_refused(self):
        for name in RADIO:
            with self.subTest(name):
                self.head = commit(self.repo, {f'a/{name}': 'x\n'})
                with self.assertRaisesRegex(contexts.Refused, name):
                    self.export(name + '.out')
                git(self.repo, 'rm', '-q', f'a/{name}')

    def test_host_folder_with_a_refused_name_is_an_error(self):
        folder = self.root / 'dl'
        (folder / 'pkg').mkdir(parents=True)
        (folder / 'pkg/WIFI_RAM_CODE_MT6582').write_text('x')
        with self.assertRaisesRegex(contexts.Refused, 'WIFI_RAM_CODE_MT6582'):
            contexts.check_folder(folder)

    def test_a_folder_it_did_not_make_is_not_removed(self):
        dest = self.root / 'mine'
        dest.mkdir()
        (dest / 'keep').write_text('x')
        with self.assertRaisesRegex(contexts.Refused, 'mine'):
            contexts.fresh(dest)
        self.assertTrue((dest / 'keep').exists())

    def test_contexts_name_the_commits_they_are_made_of(self):
        dest = self.root / 'made'
        dest.mkdir()
        contexts.stamp(dest, self.head, 'b' * 40, 'c' * 40)
        contexts.check_stamp(dest, self.head, 'b' * 40, 'c' * 40)
        for other in (('a' * 40, 'b' * 40, 'c' * 40), (self.head, 'a' * 40, 'c' * 40),
                      (self.head, 'b' * 40, 'a' * 40)):
            with self.subTest(other), self.assertRaisesRegex(contexts.Refused, 'other commits'):
                contexts.check_stamp(dest, *other)

    def test_contexts_without_commits_are_not_reused(self):
        dest = self.root / 'half'
        contexts.fresh(dest)
        with self.assertRaisesRegex(contexts.Refused, 'other commits'):
            contexts.check_stamp(dest, self.head, self.head, self.head)


class Table(unittest.TestCase):
    def test_every_input_is_listed_once(self):
        paths = [path for path, _ in contexts.PROJECT]
        for path in paths:
            covering = [other for other in paths
                        if path == other or path.startswith(other + '/')]
            self.assertEqual(covering, [path])

    def test_the_two_connectivity_headers_are_inputs(self):
        for name in ('protocol.h', 'calibration.h'):
            path = 'kernel/platform/connectivity/' + name
            self.assertTrue(contexts.listed(path), path)
