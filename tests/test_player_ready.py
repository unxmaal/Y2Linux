"""player-ready and S02y2-data: the player's files are put right before each start, and what a
player with a user of its own needs from the system. The scripts run for real on copies: each
path is below a test folder, and stand-ins take the place of the programs."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
READY = ROOT / 'buildroot/board/y2/production-overlay/usr/libexec/y2/player-ready'
S02 = ROOT / 'buildroot/board/y2/production-overlay/etc/init.d/S02y2-data'
FOLDERS = ['data/reborn'] + ['data/reborn/' + name for name in ('state', 'cache', 'logs', 'diagnostics')]
PROGRAMS = ('chown', 'chgrp', 'mount', 'mountpoint', 'start-stop-daemon', 'sysctl', 'killall', 'poweroff')
NOT_CALLED = 'the repair is not called'
MUSIC = 'y2-platform data-owner repair music --wait'
GIVE_UP = 'y2-platform data-owner give-up music'
STATE = 'run/y2-live/music-owner.json'
# Made up. The project's own key is in no test.
KEY = 'not-a-real-key-5f1c'
NO_MUSIC = 'the music is not repaired'
# Read, never written: /proc/uptime and the programs of the processes.
REAL = ('/dev/null', '/proc/uptime', '/proc/[0-9]*/exe', '/bin/sh')
NAMESPACE = subprocess.run(['unshare', '-rm', 'true'], capture_output=True).returncode == 0


def rooted(text, root, programs=PROGRAMS):
    """The script with every path below `root`; a path it does not know is an error."""
    def path(match):
        return match[0] if match[0].startswith(REAL) else str(root) + match[0]
    text = re.sub(r'(?<![\w/.}*])/(?:data|run|dev|proc|sys|etc|usr|var|tmp|bin)(?:/[\w./*\[\]-]*)?', path, text)
    for word in re.findall(r'(?<![\w}*\]])/[a-z][\w./*\[\]-]*', text):
        assert word.startswith((str(root) + '/', *REAL)), 'a path of this machine: ' + word
    for name in programs:
        text = re.sub(r'(?<![\w/.-])%s(?= )' % name, str(root / 'stand' / name), text)
    return text


class Shell:
    """One shell runs all of it; the classes at the end name them."""
    shell = ()

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='rb-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        for name in ('data', 'data/logs', 'run/y2/player', 'dev', 'etc/y2linux', 'proc/sys/fs',
                     'proc/sys/net/ipv4', 'usr/bin', 'usr/sbin', 'usr/libexec/y2', 'var/lib', 'tmp', 'stand',
                     'run/y2-live'):
            (self.root / name).mkdir(parents=True)
        self.put('data/.y2data-schema', '1\n')
        self.put('dev/kmsg', '')
        self.put('proc/sys/fs/protected_hardlinks', '0\n')
        self.put('proc/sys/net/ipv4/ip_unprivileged_port_start', '1024\n')
        for name in PROGRAMS:
            self.tool('stand/' + name, self.note(name))
        self.repair('exit 0')
        self.music('echo Ready > %s' % STATE)
        self.addCleanup(self.end_music)
        self.scripts = {}
        for name, source in (('ready', READY), ('S02', S02)):
            self.write(name, rooted(source.read_text(), self.root))

    # ---- helpers --------------------------------------------------------------------------------------

    def put(self, name, text):
        (self.root / name).write_text(text)

    def write(self, name, text):
        self.scripts[name] = self.root / name
        self.scripts[name].write_text(text)
        self.scripts[name].chmod(0o755)

    def tool(self, name, body):
        self.put(name, '#!/bin/sh\n' + body)
        (self.root / name).chmod(0o755)

    def note(self, name):
        return 'echo "%s $*" >> %s\n' % (name, self.root / 'log')

    def repair(self, then):
        """The stand-in for y2-platform; it notes the folders it finds."""
        self.tool('usr/sbin/y2-platform', self.note('y2-platform')
                  + 'case "$*" in *music*) . %s; exit;; esac\n' % (self.root / 'music')
                  + 'cd %s\nls -d %s >> found 2>/dev/null\n%s\n'
                  % (self.root, ' '.join(FOLDERS + ['run/reborn']), then))

    def music(self, then, give_up=':'):
        """What the stand-in does for the music, in the test folder."""
        self.put('music', 'cd %s\ncase "$2" in give-up) %s; exit;; esac\n%s\n' % (self.root, give_up, then))

    def works(self, then=':'):
        """A repair of the music that does not end by itself."""
        self.music(then + '\necho $$ >> works\nexec sleep 60', give_up='echo Incomplete > ' + STATE)

    def alive(self):
        return [pid for pid in self.lines('works') if Path('/proc', pid).exists()]

    def end_music(self):
        """Nothing in the background may outlive the test's folder."""
        for pid in self.alive():
            os.kill(int(pid), 9)
        self.wait(lambda: not list((self.root / 'run/y2/player').glob('music.*')))

    def state(self):
        return self.lines(STATE)

    def lines(self, name='log'):
        path = self.root / name
        return path.read_text().replace(str(self.root), '').splitlines() if path.exists() else []

    def begin(self, name='ready', action=None, before=()):
        action = action or {'ready': 'files', 'S02': 'start'}[name]
        process = subprocess.Popen([*before, *self.shell, str(self.scripts[name]), action], text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=self.root)
        self.addCleanup(self.end, process)
        return process

    def end(self, process):
        if process.poll() is None:
            process.kill()
        process.communicate(timeout=10)

    def run_script(self, name='ready', action=None, before=()):
        process = self.begin(name, action, before)
        process.communicate(timeout=60)
        return process.returncode

    def wait(self, predicate, seconds=10):
        end = time.monotonic() + seconds
        while not predicate():
            self.assertLess(time.monotonic(), end, 'deadline expired')
            time.sleep(.02)

    def place(self, word):
        """Where the first line that starts with `word` is in the log."""
        found = [i for i, line in enumerate(self.lines()) if line.startswith(word)]
        self.assertTrue(found, NOT_CALLED if word.startswith('y2-platform') else 'no ' + word)
        return found[0]

    def repaired(self):
        return [line for line in self.lines() if line.startswith('y2-platform') and 'music' not in line]

    def own_user(self):
        self.put('etc/y2linux/player-user', 'reborn\n')

    # ---- player-ready: the repair ------------------------------------------------------------------------

    def test_the_repair_runs_after_the_folders(self):
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.repaired(), ['y2-platform data-owner repair player'])
        self.assertEqual(sorted(self.lines('found')), sorted(FOLDERS + ['run/reborn']))
        self.assertEqual(self.lines('dev/kmsg'), [])

    def test_a_player_that_is_root_starts_even_when_the_repair_failed(self):
        self.repair('exit 1')
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(len(self.repaired()), 1, NOT_CALLED)
        self.assertEqual(len(self.lines('dev/kmsg')), 1)

    def test_a_player_with_its_own_user_does_not_start_after_a_failed_repair(self):
        self.own_user()
        self.repair('exit 1')
        self.assertEqual(self.run_script(), 1)
        self.assertEqual(len(self.repaired()), 1, NOT_CALLED)
        self.assertEqual(len(self.lines('dev/kmsg')), 1)
        self.repair('exit 0')
        self.assertEqual(self.run_script(), 0)

    def test_a_platform_without_the_command_counts_as_a_failed_repair(self):
        for name, make in (('older', lambda: self.repair('exit 2')),
                           ('missing', lambda: (self.root / 'usr/sbin/y2-platform').unlink())):
            for own in (False, True):
                with self.subTest(name, own=own):
                    (self.root / 'etc/y2linux/player-user').unlink(missing_ok=True)
                    (self.root / 'log').unlink(missing_ok=True)
                    self.repair('exit 0')
                    make()
                    if own:
                        self.own_user()
                    self.put('dev/kmsg', '')
                    self.assertEqual(self.run_script(), int(own))
                    self.assertEqual(len(self.lines('dev/kmsg')), 1, NOT_CALLED)

    def test_a_repair_that_hangs_is_ended_and_not_waited_for(self):
        self.own_user()
        text = self.scripts['ready'].read_text()
        self.assertIn('up + 25', text, NOT_CALLED)
        # The uptime is in whole seconds: 2 is at least one, 1 can be none.
        self.write('ready', text.replace('up + 25', 'up + 2'))
        # Not even a TERM ends it.
        self.repair("trap '' TERM\necho $$ > hangs\nwhile :; do sleep 0.1; done")
        began = time.monotonic()
        self.assertEqual(self.run_script(), 1)
        self.assertLess(time.monotonic() - began, 5)
        self.assertEqual(len(self.lines('dev/kmsg')), 1)
        self.wait(lambda: not Path('/proc', self.lines('hangs')[0]).exists())

    def test_a_stop_during_the_repair_ends_it(self):
        self.repair('echo $$ > hangs\nwhile :; do sleep 0.1; done')
        start = self.begin()
        self.wait(lambda: self.lines('hangs') or start.poll() is not None)
        self.assertTrue(self.lines('hangs'), NOT_CALLED)
        began = time.monotonic()
        self.assertEqual(self.run_script(action='stop'), 0)
        self.assertLess(time.monotonic() - began, 1)
        start.communicate(timeout=3)
        self.assertEqual(start.returncode, 3)
        self.wait(lambda: not Path('/proc', self.lines('hangs')[0]).exists())

    def test_a_term_ends_the_repair_too(self):
        # The daemon ends the script when it is stopped itself.
        self.repair('echo $$ > hangs\nwhile :; do sleep 0.1; done')
        start = self.begin()
        self.wait(lambda: self.lines('hangs') or start.poll() is not None)
        self.assertTrue(self.lines('hangs'), NOT_CALLED)
        start.terminate()
        start.communicate(timeout=3)
        self.assertEqual(start.returncode, 3)
        self.wait(lambda: not Path('/proc', self.lines('hangs')[0]).exists())

    def test_a_later_start_takes_over_from_one_that_still_repairs(self):
        self.repair('[ ! -e hangs ] || exit 0\necho $$ > hangs\nwhile :; do sleep 0.1; done')
        first = self.begin()
        self.wait(lambda: self.lines('hangs') or first.poll() is not None)
        self.assertTrue(self.lines('hangs'), NOT_CALLED)
        self.assertEqual(self.run_script(), 0)
        first.communicate(timeout=3)
        self.assertEqual(first.returncode, 3)

    def test_the_repairs_duration_is_in_the_boot_trace(self):
        self.put('run/y2/boot-trace.jsonl', '{"script":"S42","start_s":1.00,"end_s":2.00}\n')
        self.repair('sleep 0.5')
        self.assertEqual(self.run_script(), 0)
        trace = [json.loads(line) for line in self.lines('run/y2/boot-trace.jsonl')]
        self.assertEqual([line['script'] for line in trace], ['S42', 'data-owner'], NOT_CALLED)
        self.assertTrue(.4 < trace[1]['end_s'] - trace[1]['start_s'] < 5, trace[1])

    # ---- player-ready: the music -------------------------------------------------------------------------

    def test_the_music_is_repaired_only_when_the_player_has_its_own_user(self):
        self.assertEqual(self.run_script(), 0)
        self.assertNotIn(MUSIC, self.lines())
        self.own_user()
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.lines().count(MUSIC), 1, NO_MUSIC)
        self.assertLess(self.place('y2-platform data-owner repair player'), self.place(MUSIC))
        self.assertEqual(self.state(), ['Ready'])

    def test_the_music_is_repaired_at_every_start_and_also_when_the_player_is_refused(self):
        self.own_user()
        self.repair('exit 1')
        for count in (1, 2):
            self.assertEqual(self.run_script(), 1)
            self.assertEqual(self.lines().count(MUSIC), count, NO_MUSIC)

    def test_the_player_starts_once_the_state_is_there(self):
        self.own_user()
        self.works('sleep 0.5; echo Running > ' + STATE)
        began = time.monotonic()
        self.assertEqual(self.run_script(), 0)
        self.assertLess(time.monotonic() - began, 1.8)
        self.assertEqual(self.state(), ['Running'], 'started before the state')
        self.wait(self.alive, 1)

    def test_the_player_starts_after_2_s_without_the_state(self):
        # So it is with a repair that waits for one before it, and with one that hangs.
        self.own_user()
        self.works()
        began = time.monotonic()
        self.assertEqual(self.run_script(), 0)
        took = time.monotonic() - began
        self.assertTrue(1.5 < took < 4, 'waited %.1f s' % took)
        self.assertEqual((self.state(), len(self.alive())), ([], 1))

    def test_the_repair_of_the_music_holds_no_output_of_the_start(self):
        self.own_user()
        self.works()
        start = self.begin()
        start.communicate(timeout=6)
        self.assertEqual((start.returncode, len(self.alive())), (0, 1), NO_MUSIC)

    def test_a_stop_ends_the_repair_and_leaves_incomplete(self):
        self.own_user()
        for name, then in (('works', 'echo Running > ' + STATE), ('waits for another', ':')):
            with self.subTest(name):
                self.put('log', '')
                self.works(then)
                self.assertEqual(self.run_script(), 0)
                self.wait(self.alive, 1)
                began = time.monotonic()
                self.assertEqual(self.run_script(action='stop'), 0)
                self.assertLess(time.monotonic() - began, 1)
                self.wait(lambda: not self.alive(), 1)
                self.wait(lambda: self.state() == ['Incomplete'], 2)
                self.assertEqual(self.lines().count(GIVE_UP), 1)
                self.assertGreater(self.place(GIVE_UP), self.place(MUSIC))

    def test_a_stop_while_the_music_begins_leaves_no_repair(self):
        self.own_user()
        self.works()
        start = self.begin()
        self.wait(lambda: self.alive() or start.poll() is not None)
        self.assertTrue(self.alive(), NO_MUSIC)
        self.assertEqual(self.run_script(action='stop'), 0)
        start.communicate(timeout=3)
        self.assertEqual(start.returncode, 3)
        self.wait(lambda: not self.alive(), 1)

    def test_a_stop_just_before_the_music_leaves_no_repair(self):
        # The stop finds no number to end yet, so the start itself has to look.
        self.own_user()
        self.works()
        self.repair('rm -f run/y2/player/starting')
        text = self.scripts['ready'].read_text()
        self.write('ready', text.replace('wanted || { kill -KILL', 'true || { kill -KILL'))
        self.assertEqual(self.run_script(), 3)
        self.wait(lambda: not list((self.root / 'run/y2/player').glob('music.*')), 3)
        self.assertEqual(self.alive(), [])

    def test_a_repair_that_is_killed_leaves_incomplete(self):
        self.own_user()
        self.works('echo Running > ' + STATE)
        self.assertEqual(self.run_script(), 0)
        self.wait(self.alive, 1)
        self.assertNotIn(GIVE_UP, self.lines())
        os.kill(int(self.alive()[0]), 9)
        self.wait(lambda: self.state() == ['Incomplete'], 3)
        self.assertEqual(self.lines().count(GIVE_UP), 1)

    def test_a_repair_that_told_its_end_is_not_given_up(self):
        self.own_user()
        self.assertEqual(self.run_script(), 0)
        self.assertIn(MUSIC, self.lines(), NO_MUSIC)
        self.end_music()
        self.assertNotIn(GIVE_UP, self.lines())

    def test_an_old_state_does_not_count(self):
        self.own_user()
        self.put(STATE, 'Ready\n')
        self.works()
        self.assertEqual(self.run_script(), 0)
        self.assertEqual(self.state(), [], 'the old state is still there')
        self.assertEqual(len(self.alive()), 1)

    # ---- player-ready: folders ---------------------------------------------------------------------------

    def test_the_run_folder_belongs_to_the_player(self):
        self.assertEqual(self.run_script(), 0)
        self.assertIn('chown 991:991 /run/reborn', self.lines(), NOT_CALLED)
        self.assertEqual((self.root / 'run/reborn').stat().st_mode & 0o7777, 0o700)

    def test_the_folders_are_not_made_through_a_link(self):
        for name in FOLDERS + ['run/reborn']:
            with self.subTest(name):
                shutil.rmtree(self.root / 'data/reborn', ignore_errors=True)
                shutil.rmtree(self.root / 'run/reborn', ignore_errors=True)
                self.put('log', '')
                target = self.root / 'elsewhere'
                target.mkdir(mode=0o755)
                path = self.root / name
                path.parent.mkdir(exist_ok=True)
                path.symlink_to(target)
                self.assertEqual(self.run_script(), 1)
                self.assertEqual(os.listdir(target), [])
                self.assertEqual(target.stat().st_mode & 0o7777, 0o755)
                self.assertEqual(self.lines(), [])
                path.unlink()
                target.rmdir()

    def broken_folder(self, name, breaks):
        """A start with and without a user of its own when `breaks` has spoilt the folder `name`."""
        for own in (False, True):
            with self.subTest(name, own=own):
                for old in ('data/reborn', 'run/reborn', 'etc/y2linux/player-user'):
                    if (self.root / old).is_dir() and not (self.root / old).is_symlink():
                        shutil.rmtree(self.root / old)
                    (self.root / old).unlink(missing_ok=True)
                (self.root / name).parent.mkdir(exist_ok=True)
                breaks(self.root / name)
                self.put('dev/kmsg', '')
                self.put('log', '')
                if own:
                    self.own_user()
                self.assertEqual(self.run_script(), 1)
                self.assertEqual(self.repaired(), [])
                self.assertEqual(len(self.lines('dev/kmsg')), int(own))
                if own:
                    self.assertIn(' /%s ' % name, self.lines('dev/kmsg')[0])

    def test_a_link_in_place_of_a_folder_shows_the_failure(self):
        target = self.root / 'elsewhere'
        target.mkdir(mode=0o755)
        for name in FOLDERS + ['run/reborn']:
            self.broken_folder(name, lambda path: path.symlink_to(target))
            self.assertEqual((os.listdir(target), target.stat().st_mode & 0o7777), ([], 0o755))
        self.assertNotIn('chown 991:991 /run/reborn', self.lines(), 'the owner goes through the link')

    def test_a_file_in_place_of_a_folder_shows_the_failure(self):
        for name in FOLDERS + ['run/reborn']:
            self.broken_folder(name, lambda path: path.write_text('kept'))

    def test_a_folder_that_cannot_be_made_shows_the_failure(self):
        self.write('ready', rooted(READY.read_text(), self.root, PROGRAMS + ('mkdir',)))
        for name in FOLDERS + ['run/reborn']:
            self.tool('stand/mkdir', 'case "$2" in %s|%s/*) exit 1;; esac\nexec %s "$@"\n'
                      % (self.root / name, self.root / name, shutil.which('mkdir')))
            self.broken_folder(name, lambda path: None)

    def test_a_link_put_there_after_the_look_is_not_followed(self):
        target, state = self.root / 'elsewhere', self.root / 'data/reborn/state'
        target.mkdir(mode=0o755)
        swap = 'if [ -d %s ] && [ ! -L %s ]; then mv %s %s.old; ln -s %s %s; fi\n' % (
            state, state, state, state, target, state)
        real = {name: shutil.which(name) for name in ('mkdir', 'chmod')}
        for name, body in (('mkdir', real['mkdir'] + ' "$@"\n' + swap), ('chmod', swap + real['chmod'] + ' "$@"\n')):
            with self.subTest(name):
                shutil.rmtree(self.root / 'data/reborn', ignore_errors=True)
                self.write('ready', rooted(READY.read_text(), self.root, PROGRAMS + (name,)))
                self.tool('stand/' + name, body)
                self.run_script()
                self.assertTrue(state.is_symlink(), 'no swap')
                self.assertEqual(target.stat().st_mode & 0o7777, 0o755)

    @unittest.skipUnless(NAMESPACE, 'no user namespace to mount in (unshare -rm)')
    def test_a_full_or_read_only_data_holds_nothing_up(self):
        data = self.root / 'data'
        make = 'mount -t tmpfs -o size=64k t %s; cd %s; echo 1 > .y2data-schema; mkdir -p logs/player %s; ' % (
            data, data, ' '.join(name[5:] for name in FOLDERS))
        for name, then in (('full', 'cat /dev/zero > fill 2>/dev/null || :'),
                           ('read-only', 'mount -o remount,bind,ro %s' % data)):
            with self.subTest(name):
                self.put('log', '')
                before = ['unshare', '-rm', 'sh', '-ec', make + then + '\nexec "$@"', 'sh']
                self.assertEqual(self.run_script(before=before), 0)
                self.assertEqual(len(self.repaired()), 1, NOT_CALLED)

    # ---- S02y2-data -----------------------------------------------------------------------------------

    def test_hard_links_are_protected(self):
        self.assertEqual(self.run_script('S02'), 0)
        self.assertEqual(self.lines('proc/sys/fs/protected_hardlinks'), ['1'])

    def test_the_data_folder_lets_the_player_through(self):
        data, schema = self.root / 'data', self.root / 'data/.y2data-schema'
        data.chmod(0o700)
        schema.chmod(0o600)
        self.assertEqual(self.run_script('S02'), 0)
        self.assertEqual((data.stat().st_mode & 0o7777, schema.stat().st_mode & 0o7777), (0o755, 0o644))
        self.assertEqual(schema.read_text(), '1\n')
        self.assertEqual(self.lines('dev/kmsg'), [])

    def test_the_schema_file_is_not_changed_through_a_link(self):
        target = self.root / 'elsewhere'
        target.write_text('1\n')
        target.chmod(0o600)
        (self.root / 'data/.y2data-schema').unlink()
        (self.root / 'data/.y2data-schema').symlink_to(target)
        self.assertEqual(self.run_script('S02'), 0)
        self.assertEqual(target.stat().st_mode & 0o7777, 0o600)
        self.assertEqual(len(self.lines('dev/kmsg')), 1, 'the link is not named')

    def test_the_reserve_is_open_to_the_player(self):
        self.assertEqual(self.run_script('S02'), 0)
        self.assertEqual([line for line in self.lines() if line.startswith('mount ')],
                         ['mount -o remount,resgid=991 /data'])

    def test_the_sync_program_finds_its_folder(self):
        folder = self.root / 'data/ponticello'
        self.assertEqual(self.run_script('S02'), 0)
        self.assertFalse(folder.exists(), 'made without the program')
        self.tool('usr/bin/ponticello-pull', '')
        self.tool('stand/chown', self.note('chown') + 'exit 1\n')
        self.assertEqual(self.run_script('S02'), 0)
        self.assertFalse(folder.exists(), 'a folder of root stays for ever')
        self.assertEqual(len(self.lines('dev/kmsg')), 1)
        self.tool('stand/chown', self.note('chown'))
        self.assertEqual(self.run_script('S02'), 0)
        self.assertEqual(folder.stat().st_mode & 0o7777, 0o700)
        self.assertEqual(sorted(p.name for p in folder.parent.glob('ponticello*')), ['ponticello'])
        self.assertEqual(self.lines()[self.place('chown 991:991 /data/ponticello')],
                         'chown 991:991 /data/ponticello.new')

    def test_a_sync_folder_that_is_there_stays_as_it_is(self):
        self.tool('usr/bin/ponticello-pull', '')
        folder = self.root / 'data/ponticello'
        folder.mkdir(mode=0o750)
        (folder / 'pairing.json').write_text('{}')
        before = folder.stat()
        self.assertEqual(self.run_script('S02'), 0)
        after = folder.stat()
        self.assertEqual((after.st_ino, after.st_mode, after.st_mtime_ns),
                         (before.st_ino, before.st_mode, before.st_mtime_ns))
        self.assertEqual((folder / 'pairing.json').read_text(), '{}')
        self.assertEqual([line for line in self.lines() if 'ponticello' in line], [])

    def test_none_of_these_stops_the_script_when_it_fails(self):
        root = self.root
        real = shutil.which('chmod')
        self.tool('stand/chmod', 'case "$2" in %s/data|%s/data/.y2data-schema) exit 1;; esac\nexec %s "$@"\n'
                  % (root, root, real))
        for name in ('mount', 'chown'):
            self.tool('stand/' + name, self.note(name) + 'exit 1\n')
        self.write('S02', rooted(S02.read_text(), root, PROGRAMS + ('chmod',)))
        link = root / 'proc/sys/fs/protected_hardlinks'
        link.unlink()
        link.mkdir()
        for kmsg in (True, False):
            with self.subTest(kmsg=kmsg):
                if not kmsg:
                    (root / 'dev/kmsg').unlink()
                    (root / 'dev/kmsg').mkdir()
                self.assertEqual(self.run_script('S02'), 0)
                self.assertTrue((root / 'data/network/wpa_supplicant.conf').exists())
                self.assertTrue((root / 'run/y2-live').is_dir())
                if kmsg:
                    self.assertEqual(len(self.lines('dev/kmsg')), 4)
                    self.put('dev/kmsg', '')
        # In player-ready: no owner for the run folder, no trace, no line and no place for the mark.
        self.own_user()
        self.repair('exit 1')
        (root / 'run/y2/boot-trace.jsonl').mkdir()
        self.assertEqual(self.run_script(), 1)
        self.assertEqual(len(self.repaired()), 1, NOT_CALLED)

    # ---- player-ready: root's files that the player may read --------------------------------------------

    def copied(self):
        return sorted(path.name for path in (self.root / 'run/y2').iterdir() if path.is_file())

    def test_the_two_files_are_copied_for_the_players_group(self):
        (self.root / 'usr/share/reborn').mkdir(parents=True)
        (self.root / 'data/bluetooth').mkdir()
        self.put('usr/share/reborn/lastfm-api.json', KEY)
        self.put('data/bluetooth/enabled', '1')
        self.assertEqual(self.run_script(action='copies'), 0)
        self.assertEqual(self.copied(), ['bluetooth-enabled', 'lastfm-api.json'])
        self.assertEqual(self.lines('run/y2/lastfm-api.json'), [KEY])
        for name in self.copied():
            self.assertEqual((self.root / 'run/y2' / name).stat().st_mode & 0o7777, 0o640)
        self.assertEqual(self.lines(), ['chgrp 991 /run/y2/.lastfm-api.json.tmp', 'chgrp 991 /run/y2/.bluetooth-enabled.tmp'])
        (self.root / 'usr/share/reborn/lastfm-api.json').unlink()
        self.assertEqual(self.run_script(action='copies'), 0)
        self.assertEqual(self.copied(), ['bluetooth-enabled'], 'an old copy stays')

    def test_a_copy_that_fails_leaves_none_and_holds_nothing_up(self):
        (self.root / 'data/bluetooth').mkdir()
        self.put('data/bluetooth/enabled', '1')
        self.tool('stand/chgrp', 'exit 1\n')
        self.assertEqual(self.run_script(action='copies'), 0)
        self.assertEqual(self.copied(), [])
        self.tool('stand/chgrp', '')
        target = self.root / 'elsewhere'
        target.write_text('kept')
        (self.root / 'run/y2/bluetooth-enabled').symlink_to(target)
        (self.root / 'run/y2/.bluetooth-enabled.tmp').symlink_to(target)
        self.assertEqual(self.run_script(action='copies'), 0)
        self.assertEqual((target.read_text(), self.copied()), ('kept', ['bluetooth-enabled']))
        self.assertFalse((self.root / 'run/y2/bluetooth-enabled').is_symlink())

    def test_a_term_while_a_key_is_copied_leaves_no_part_and_says_nothing(self):
        (self.root / 'usr/share/reborn').mkdir(parents=True)
        self.put('usr/share/reborn/lastfm-api.json', KEY)
        self.tool('stand/chgrp', 'echo here >> %s\nsleep 0.5\n' % (self.root / 'log'))
        start = self.begin(action='copies')
        self.wait(self.lines)
        start.terminate()
        said = start.communicate(timeout=3)
        self.assertEqual((said, self.copied()), (('', ''), []))



class BusyBox(Shell, unittest.TestCase):
    """The player's own shell."""
    shell = ('busybox', 'sh')

    def setUp(self):
        if not shutil.which('busybox'):
            self.skipTest('no busybox here')
        super().setUp()


class Sh(Shell, unittest.TestCase):
    shell = ('sh',)


if __name__ == '__main__':
    unittest.main()
