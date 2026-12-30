"""The state folder is made at boot, before the player that watches it starts."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INIT = ROOT / 'buildroot/board/y2/production-overlay/etc/init.d'
PACKAGE = ROOT / 'buildroot/package/reborn'
SESSION = ROOT / 'buildroot/package/y2-session'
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
        files = [path for folder in (INIT, PACKAGE, SESSION) for path in folder.iterdir() if path.is_file()]
        names = sorted(path.name for path in files)
        self.assertLess(names.index('S02y2-data'), names.index('S90y2-session'))
        # Only one makes it or changes it; others may name a state in it.
        folder = re.compile(re.escape(LIVE.encode()) + rb'(?!/[\w-]+\.json\b)')
        naming = [path for path in files if folder.search(path.read_bytes())]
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


PORTS = 'proc/sys/net/ipv4/ip_unprivileged_port_start'
FIRMWARE = ('data/firmware', 'data/firmware/mt6582')
BINDS = ['/data/bluetooth/bluez /var/lib/bluetooth', '/data/bluetooth/bluealsa /var/lib/bluealsa',
         '/data/system/dbus /tmp/dbus']
ABSOLUTE = re.compile(r'(?<![\w.$}*/-])/[^\s]*')


class WholeScript:
    """All of S02y2-data on a copy: each path, /dev/null too, is below the test folder."""
    shell = ()
    user = None

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='lf-')
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        for name in ('data', 'dev', 'proc/sys/fs', 'proc/sys/net/ipv4', 'run', 'var/lib', 'tmp', 'stand',
                     'outside/mt6582'):
            (self.root / name).mkdir(parents=True)
        self.put('data/.y2data-schema', '1\n')
        self.put('dev/kmsg', '')
        self.put('proc/mounts', '/dev/mmcblk0p9 %s/data ext4 rw 0 0\n' % self.root)
        self.put('proc/sys/fs/protected_hardlinks', '0\n')
        self.put(PORTS, '1024\n')
        self.put('outside/file', 'kept')
        self.put('outside/mt6582/file', 'kept')
        self.outside = [self.root / 'outside' / name for name in ('', 'file', 'mt6582', 'mt6582/file')]
        for path in self.outside:
            path.chmod(0o755 if path.is_dir() else 0o644)
        # The mode a path has when its group changes is written down with it.
        self.stand_in('chgrp', 'for p in "$@"; do [ "$p" = 991 ] || '
                               'echo "chgrp $1 $p $(stat -c %a "$p")" >> LOG; done')
        self.stand_in('mount', 'echo "mount $*" >> LOG')
        self.stand_in('mountpoint', 'exit 1')
        self.stand_in('sync', 'exit 0')
        for name in ('chmod', 'mkdir'):
            self.stand_in(name, 'exec %s "$@"' % shutil.which(name))

    def put(self, name, text, mode=0o600):
        path = self.root / name
        path.write_text(text)
        path.chmod(mode)

    def stand_in(self, name, body):
        self.put('stand/' + name, '#!/bin/sh\n%s\n' % body.replace('LOG', str(self.root / 'log')), 0o755)

    def run_script(self, binds=BINDS, told=False):
        text = re.sub(r'(?<![\w.$}*/-])/(?=[a-z])', str(self.root) + '/', SCRIPT.read_text())
        for word in ABSOLUTE.findall(text):
            self.assertTrue(word.startswith(str(self.root) + '/'), 'a path of this machine: ' + word)
        for name in ('chgrp', 'mount', 'mountpoint', 'sync', 'chmod', 'mkdir'):
            text = re.sub(r'(?<![\w/.-])%s(?=\s)' % name, str(self.root / 'stand' / name), text)
        self.assertNotIn('../', text)
        self.put('copy', text, 0o644)
        (self.root / 'log').write_text('')
        result = subprocess.run([*self.shell, str(self.root / 'copy'), 'start'], capture_output=True,
                                text=True, timeout=30, user=self.user)
        self.assertEqual((result.returncode, '' if told else result.stderr), (0, ''), result.stderr)
        log = (self.root / 'log').read_text().replace(str(self.root), '').splitlines()
        self.assertEqual([line.partition('--bind ')[2] for line in log if '--bind' in line], binds)
        return log

    def mode(self, name):
        return (self.root / name).stat().st_mode & 0o7777

    def kmsg(self):
        return (self.root / 'dev/kmsg').read_text().splitlines()

    def not_writable(self):
        """/data as after a filesystem error: nothing in it can be made or changed."""
        for name in ('chmod', 'mkdir'):
            self.stand_in(name, 'case " $* " in *" DATA"[\\ /]*) echo "$0: Read-only file system" >&2; exit 1;; esac\n'
                                'exec %s "$@"'.replace('DATA', str(self.root / 'data')) % shutil.which(name))
        for folder in [self.root / 'data', *(self.root / 'data').rglob('*')]:
            if folder.is_dir():
                folder.chmod(0o555)
                self.addCleanup(folder.chmod, 0o755)
        try:
            (self.root / 'data/probe').touch()
        except PermissionError:
            return
        # Root writes to any folder, but not in the build container, which has no other user.
        (self.root / 'data/probe').unlink()
        self.user = 65534
        (self.root / 'log').touch()
        for path in [self.root, *self.root.rglob('*')]:
            os.chown(path, self.user, -1)

    def saved(self):
        paths = sorted((self.root / 'data').rglob('*'))
        return [(str(p), p.stat().st_mode, p.is_file() and p.read_bytes()) for p in paths]

    def test_a_data_disk_that_takes_nothing_still_gets_the_rest_of_the_start(self):
        self.run_script()
        (self.root / 'data/network/wpa_supplicant.conf').write_text('cut short')
        shutil.rmtree(self.root / 'run')
        (self.root / 'run').mkdir()
        self.not_writable()
        before = self.saved()
        log = self.run_script(told=True)
        self.assertEqual(self.saved(), before)
        self.assertEqual((self.mode('run/y2-live'), self.mode('run/y2')), (0o2750, 0o710))
        for name in ('activity.lock', 'suspend.lock'):
            self.assertEqual(self.mode('run/y2/' + name), 0o640)
        self.assertTrue([line for line in log if line.startswith('chgrp') and line.split()[-2].endswith('/run/y2-live')], log)
        self.assertIn('Y2: data: %s/data takes no changes; this start leaves it as it is' % self.root, self.kmsg())

    def test_folders_that_cannot_be_made_are_not_bound(self):
        self.not_writable()
        self.run_script(binds=[], told=True)
        self.assertEqual(self.mode('run/y2-live'), 0o2750)

    def installed(self, mode):
        for name in (*FIRMWARE, 'data/firmware/inbox'):
            (self.root / name).mkdir()
            (self.root / name).chmod(mode)
        (self.root / 'data/firmware/inbox').chmod(0o700)
        self.put('data/firmware/mt6582/WMT_SOC.cfg', 'x')
        self.put('data/firmware/mt6582/open', 'x', 0o644)

    def test_the_firmware_folders_can_be_passed_through(self):
        for before in (0o700, 0o755):
            with self.subTest(before=oct(before)):
                shutil.rmtree(self.root / 'data/firmware', ignore_errors=True)
                self.installed(before)
                log = self.run_script()
                self.assertEqual([self.mode(name) for name in FIRMWARE], [0o710, 0o710])
                self.assertEqual([line for line in log if '/data/firmware' in line],
                                 ['chgrp 991 /%s %o' % (name, before) for name in FIRMWARE])
                # No file in them opens, and one that was open closes.
                for name in ('WMT_SOC.cfg', 'open'):
                    self.assertEqual(self.mode('data/firmware/mt6582/' + name), 0o600)
                self.assertEqual(self.mode('data/firmware/inbox'), 0o700)
                self.assertEqual(self.kmsg(), [])

    def test_missing_firmware_folders_are_not_made(self):
        self.run_script()
        self.assertFalse((self.root / 'data/firmware').exists())
        self.assertEqual(self.kmsg(), [])
        (self.root / 'data/firmware').mkdir(mode=0o700)
        self.run_script()
        self.assertEqual(self.mode('data/firmware'), 0o710, 'the folder is as before')
        self.assertFalse((self.root / 'data/firmware/mt6582').exists())
        self.assertEqual(self.kmsg(), [])

    def test_what_is_in_place_of_a_firmware_folder_is_left_alone(self):
        before = [path.stat() for path in self.outside]
        for name in FIRMWARE:
            for kind in ('link', 'dangling link', 'file', 'mount'):
                with self.subTest(name, kind=kind):
                    if (self.root / 'data/firmware').is_dir() and not (self.root / 'data/firmware').is_symlink():
                        shutil.rmtree(self.root / 'data/firmware')
                    (self.root / 'data/firmware').unlink(missing_ok=True)
                    self.put('dev/kmsg', '')
                    self.put('proc/mounts', '')
                    path = self.root / name
                    path.parent.mkdir(exist_ok=True)
                    if kind == 'link':
                        path.symlink_to(self.root / 'outside')
                    elif kind == 'dangling link':
                        path.symlink_to(self.root / 'absent')
                    elif kind == 'file':
                        self.put(name, 'kept', 0o644)
                    else:
                        path.mkdir()
                        path.chmod(0o755)
                        self.put('proc/mounts', '/dev/mmcblk0p9 %s ext4 rw 0 0\n' % path)
                    log = self.run_script()
                    self.assertFalse([line for line in log if line.startswith('chgrp 991 /%s ' % name)])
                    if kind in ('file', 'mount'):
                        self.assertEqual(self.mode(name), 0o644 if kind == 'file' else 0o755)
                    self.assertFalse((self.root / 'absent').exists())
                    self.assertEqual(len(self.kmsg()), 1, 'it is not named')
        after = [path.stat() for path in self.outside]
        self.assertEqual([(s.st_mode, s.st_gid, s.st_ctime_ns) for s in after],
                         [(s.st_mode, s.st_gid, s.st_ctime_ns) for s in before])

    def test_a_link_among_the_firmware_files_is_not_followed(self):
        self.installed(0o700)
        (self.root / 'data/firmware/mt6582/link').symlink_to(self.root / 'outside/file')
        self.run_script()
        self.assertEqual(self.mode('data/firmware/mt6582'), 0o710, 'the folder is as before')
        self.assertEqual(self.mode('outside/file'), 0o644)

    def test_ports_from_80_up_are_open_to_every_user(self):
        self.run_script()
        self.assertEqual((self.root / PORTS).read_text(), '80\n')
        self.assertEqual(self.kmsg(), [])

    def test_a_missing_port_setting_is_one_line(self):
        shutil.rmtree(self.root / 'proc/sys/net')
        self.run_script()
        self.assertEqual(len(self.kmsg()), 1)

    def test_a_folder_that_cannot_be_changed_is_one_line(self):
        """As on a read-only or a full /data."""
        self.installed(0o700)
        for name in ('chgrp', 'chmod'):
            with self.subTest(name):
                self.put('dev/kmsg', '')
                kept = (self.root / 'stand' / name).read_text()
                self.stand_in(name, 'case "$2" in */data/firmware*) echo "$0: Read-only file system" >&2; '
                                    'exit 1;; esac\n' + kept.partition('\n')[2])
                self.run_script()
                self.assertEqual([self.mode(folder) for folder in FIRMWARE], [0o700, 0o700])
                self.assertEqual(len(self.kmsg()), 1)
                self.put('stand/' + name, kept, 0o755)


class WholeScriptBusyBox(WholeScript, unittest.TestCase):
    """The player's own shell."""
    shell = ('busybox', 'sh')

    def setUp(self):
        if not shutil.which('busybox'):
            self.skipTest('no busybox here')
        super().setUp()


class WholeScriptSh(WholeScript, unittest.TestCase):
    shell = ('sh',)


if __name__ == '__main__':
    unittest.main()
