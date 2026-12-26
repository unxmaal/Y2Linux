"""The state folder is made at boot, before the player that watches it starts."""
from pathlib import Path
import os
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INIT = ROOT / 'buildroot/board/y2/production-overlay/etc/init.d'
PACKAGE = ROOT / 'buildroot/package/reborn'
SCRIPT = INIT / 'S02y2-data'
LIVE = '/run/y2-live'
BEFORE = 'chmod 700 /run/y2/factory /run/y2/leases /run/wpa_supplicant'
MISSING = 'S02y2-data has no /run/y2-live'
LOCKS = ('activity.lock', 'suspend.lock')
RUNTIME = re.compile(r'/run/y2(?![\w/-])|/run/y2/(?:activity|suspend)\.lock')
# The only forms that are ever run for /run/y2 and its locks.
PATH_RE = r'/run/y2(?:/(?:activity|suspend)\.lock)?'
FORMS = (rf'(?:chgrp 991|chmod [0-7]{{3,4}})(?: {PATH_RE})+',
         rf'\[ ! -L {PATH_RE} \](?: && \[ ! -L {PATH_RE} \])* \|\| exit 1',
         rf'\[ -e ({PATH_RE}) \] \|\| : > \1')


class LiveFolder(unittest.TestCase):
    def test_the_folder_is_made_for_its_group(self):
        lines = [line for line in SCRIPT.read_text().splitlines() if LIVE in line]
        self.assertEqual(len(lines), 3, MISSING)
        for line in lines:
            # Nothing but these forms is ever run, so the real /run cannot be touched.
            self.assertRegex(line, r'\A(mkdir -p|chgrp 991|chmod [0-7]{3,4}) /run/y2-live\Z')
        for before in (None, 0o700):
            with self.subTest(before=before), tempfile.TemporaryDirectory() as temp:
                self.assertRegex(temp, r'\A[\w./-]+\Z')
                folder = Path(temp) / 'y2-live'
                if before is not None:
                    folder.mkdir()
                    folder.chmod(before)
                log = Path(temp) / 'chgrp.log'
                fake = Path(temp) / 'chgrp'
                fake.write_text('#!/bin/sh\necho "$*" >> ' + str(log) + '\n')
                fake.chmod(0o755)
                env = dict(os.environ, PATH=temp + os.pathsep + os.environ['PATH'])
                script = '\n'.join(['set -eu', 'umask 077', *lines]).replace('/run/', temp + '/')
                subprocess.run(['sh', '-c', script], env=env, check=True, timeout=30)
                self.assertEqual(log.read_text(), f'991 {folder}\n')
                self.assertEqual(folder.stat().st_mode & 0o7777, 0o2750)

    def test_the_folder_is_made_before_the_player_starts(self):
        files = [path for folder in (INIT, PACKAGE) for path in folder.iterdir() if path.is_file()]
        names = sorted(path.name for path in files)
        self.assertLess(names.index('S02y2-data'), names.index('S90reborn'))
        naming = [path for path in files if LIVE.encode() in path.read_bytes()]
        self.assertEqual(naming, [SCRIPT], MISSING)

    def test_the_lines_follow_the_other_folders(self):
        lines = SCRIPT.read_text().splitlines()
        after = lines.index(BEFORE) + 1
        made = ['mkdir -p ' + LIVE, 'chgrp 991 ' + LIVE, 'chmod 2750 ' + LIVE]
        self.assertEqual(lines[after:after + 3], made, MISSING)

    def run_runtime_lines(self, temp):
        """Run the lines about /run/y2 and its locks in `temp`, with a chgrp that only notes."""
        self.assertRegex(temp, r'\A[\w./-]+\Z')
        lines = [line for line in SCRIPT.read_text().splitlines() if RUNTIME.search(line)]
        self.assertTrue(lines, 'S02y2-data has no lock files')
        for line in lines:
            self.assertTrue(any(re.fullmatch(form, line) for form in FORMS), line)
        fake = Path(temp) / 'chgrp'
        fake.write_text('#!/bin/sh\necho "$*" >> ' + temp + '/chgrp.log\n')
        fake.chmod(0o755)
        env = dict(os.environ, PATH=temp + os.pathsep + os.environ['PATH'])
        script = '\n'.join(['set -eu', 'umask 077', *lines]).replace('/run/', temp + '/')
        return subprocess.run(['sh', '-c', script], env=env, timeout=30).returncode

    def test_the_runtime_folder_and_its_locks_are_for_the_group(self):
        for before in (None, b'held'):
            with self.subTest(before=before), tempfile.TemporaryDirectory() as temp:
                folder = Path(temp) / 'y2'
                folder.mkdir(mode=0o700)
                locks = [folder / name for name in LOCKS]
                held = []
                if before is not None:
                    for lock in locks:
                        lock.write_bytes(before)
                        lock.chmod(0o600)
                        # Held open, so that a replacement cannot be given the same inode.
                        held.append(lock.open('rb'))
                        self.addCleanup(held[-1].close)
                self.assertEqual(self.run_runtime_lines(temp), 0)
                self.assertEqual(folder.stat().st_mode & 0o7777, 0o710)
                for lock in locks:
                    self.assertFalse(lock.is_symlink())
                    self.assertEqual(lock.stat().st_mode & 0o7777, 0o640)
                    self.assertEqual(lock.read_bytes(), before or b'')
                for file, lock in zip(held, locks):
                    self.assertEqual(os.fstat(file.fileno()).st_ino, lock.stat().st_ino)
                grouped = []
                for line in (Path(temp) / 'chgrp.log').read_text().splitlines():
                    group, *paths = line.split()
                    self.assertEqual(group, '991')
                    grouped += paths
                self.assertEqual(sorted(grouped), sorted(map(str, [folder, *locks])))

    def test_a_link_in_place_of_a_lock_is_not_followed(self):
        for name in LOCKS:
            for points_at in ('kept', 'absent'):
                with self.subTest(name, points_at=points_at), \
                        tempfile.TemporaryDirectory() as temp:
                    folder = Path(temp) / 'y2'
                    folder.mkdir()
                    target = Path(temp) / points_at
                    if points_at == 'kept':
                        target.write_bytes(b'kept')
                        target.chmod(0o600)
                    (folder / name).symlink_to(target)
                    self.assertNotEqual(self.run_runtime_lines(temp), 0)
                    if points_at == 'kept':
                        self.assertEqual(target.read_bytes(), b'kept')
                        self.assertEqual(target.stat().st_mode & 0o7777, 0o600)
                    else:
                        self.assertFalse(target.exists())


if __name__ == '__main__':
    unittest.main()
