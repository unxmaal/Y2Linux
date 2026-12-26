"""The owner's SFTP root (production overlay usr/libexec/sftp-server): Internal Storage when it is mounted
and its record says Ready, /data/music otherwise. The record is written compact ("state":"Ready")."""
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / 'buildroot/board/y2/production-overlay/usr/libexec/sftp-server'


class SftpRoot(unittest.TestCase):
    def root_for(self, record, mounted=True):
        with tempfile.TemporaryDirectory() as scratch:
            scratch = Path(scratch)
            (scratch / 'bin').mkdir()
            mountpoint = scratch / 'bin/mountpoint'
            mountpoint.write_text('#!/bin/sh\nexit %d\n' % (0 if mounted else 1))
            mountpoint.chmod(0o755)
            server = scratch / 'y2-sftp-server'
            server.write_text('#!/bin/sh\necho "$2"\n')
            server.chmod(0o755)
            path = scratch / 'internal-media.json'
            if record is not None:
                path.write_text(record)
            # The script's device paths, pointed at the scratch copies.
            text = SCRIPT.read_text().replace('/run/y2/internal-media.json', str(path)).replace(
                '/usr/libexec/y2-sftp-server', str(server))
            script = scratch / 'sftp-server'
            script.write_text(text)
            script.chmod(0o755)
            result = subprocess.run([str(script)], capture_output=True, text=True, check=True,
                                    env={**os.environ, 'PATH': '%s:/usr/bin:/bin' % (scratch / 'bin')})
            return result.stdout.strip()

    def test_compact_ready_record_roots_at_internal_storage(self):
        # atomic_json's separators: the form on the player (the grep wanted a space before).
        self.assertEqual(self.root_for('{"schema":1,"state":"Ready","mounted":true}'), '/media/internal/music')

    def test_spaced_ready_record_also_counts(self):
        self.assertEqual(self.root_for('{"state": "Ready"}'), '/media/internal/music')

    def test_other_states_and_missing_record_use_the_data_folder(self):
        self.assertEqual(self.root_for('{"state":"Unavailable"}'), '/data/music')
        self.assertEqual(self.root_for('{"state":"ReadyNot"}'), '/data/music')
        self.assertEqual(self.root_for(None), '/data/music')

    def test_unmounted_internal_storage_uses_the_data_folder(self):
        self.assertEqual(self.root_for('{"state":"Ready"}', mounted=False), '/data/music')


class SftpOwner(unittest.TestCase):
    """What arrived belongs to the player's user afterwards; nobody waits for that. The repair here
    waits for a file `go`, as the real one does for its lock, and ends when its folder is gone."""
    PATIENCE = 20
    SERVER = 'cat\n'
    REPAIR = '''echo "repair $*" >> $here/log
(ls -l /proc/$$/fd > $here/open)
cut -d ' ' -f 1,6 /proc/$$/stat > $here/session
while [ -d $here ] && [ ! -e $here/go ]; do sleep 0.02; done
[ ! -d $here ] || echo repaired >> $here/log
'''

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.scratch = Path(scratch.name)
        self.mark = self.scratch / 'player-user'
        self.mark.write_text('reborn\n')
        self.program('y2-platform', self.REPAIR)
        self.serve(self.SERVER)
        text = SCRIPT.read_text()
        for name in ('/usr/libexec/y2-sftp-server', '/etc/y2linux/player-user', '/usr/sbin/y2-platform',
                     '/run/y2/internal-media.json'):
            text = text.replace(name, str(self.scratch / Path(name).name))
        self.program('sftp-server', text, head='')

    def program(self, name, body, head='#!/bin/sh\nhere=%s\n'):
        path = self.scratch / name
        path.write_text((head % self.scratch if head else '') + body)
        path.chmod(0o755)

    def serve(self, body):
        self.program('y2-sftp-server', 'echo server >> $here/log\n' + body)

    def session(self, **options):
        """The program on the computer: its three pipes, as dropbear gives them to the script."""
        command = options.pop('command', [str(self.scratch / 'sftp-server')])
        return subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, env={**os.environ, 'SFTP_TEST': str(self.scratch)}, **options)

    def run_session(self):
        """(exit code, output) once every pipe is at its end."""
        with self.session() as session:
            try:
                output, errors = session.communicate(b'a song', timeout=self.PATIENCE)
            except subprocess.TimeoutExpired:
                (self.scratch / 'go').touch()
                self.fail('the connection stays open')
        # What the shell says of a server that was killed.
        self.assertIn(errors, (b'', b'Terminated\n'))
        return session.returncode, output

    def log(self):
        path = self.scratch / 'log'
        return path.read_text().splitlines() if path.exists() else []

    def until(self, what, holds):
        end = time.monotonic() + self.PATIENCE
        while not holds():
            self.assertLess(time.monotonic(), end, what)
            time.sleep(0.02)

    def processes(self):
        """What the sessions started and is still there."""
        found = []
        for path in Path('/proc').glob('[0-9]*/environ'):
            try:
                if ('SFTP_TEST=%s' % self.scratch).encode() in path.read_bytes().split(b'\0'):
                    found.append((path.parent / 'cmdline').read_bytes())
            except OSError:
                pass
        return found

    def finish(self, repairs=1):
        (self.scratch / 'go').touch()
        self.until('nothing is repaired', lambda: self.log().count('repaired') == repairs)
        self.until('a process is left', lambda: not self.processes())

    def test_the_owner_is_put_right_after_the_session(self):
        self.assertEqual(self.run_session(), (0, b'a song'))
        self.until('nothing is repaired', lambda: (self.scratch / 'session').exists()
                   and (self.scratch / 'session').read_text().endswith('\n'))
        self.assertEqual(self.log(), ['server', 'repair data-owner repair music --wait'])
        pid, session = (self.scratch / 'session').read_text().split()
        self.assertEqual(pid, session, 'no session of its own')
        self.finish()

    def test_the_session_ends_while_the_repair_still_waits(self):
        # Descriptors above 2 as well, whatever started the script may have left it some.
        read, write = os.pipe()
        self.addCleanup(os.close, read)
        inherit = ('import os, sys\nwrite = int(sys.argv[1])\n'
                   'for n in (3, 5, 9):\n    os.dup2(write, n)\n'
                   'if write not in (3, 5, 9):\n    os.close(write)\n'
                   'os.execv(sys.argv[2], sys.argv[2:])\n')
        command = [sys.executable, '-c', inherit, str(write), str(self.scratch / 'sftp-server')]
        with self.session(command=command, pass_fds=(write,)) as session:
            os.close(write)
            try:
                output, _ = session.communicate(b'a song', timeout=self.PATIENCE)
                ended = bool(select.select([read], [], [], self.PATIENCE)[0])
            except subprocess.TimeoutExpired:
                output, ended = None, False
            if not ended:
                (self.scratch / 'go').touch()
        self.assertTrue(ended, 'the connection stays open')
        self.assertEqual((session.returncode, output), (0, b'a song'))
        self.until('nothing is repaired', lambda: (self.scratch / 'session').exists())
        self.assertNotIn('repaired', self.log())
        links = [line.split(' -> ') for line in (self.scratch / 'open').read_text().splitlines() if ' -> ' in line]
        targets = {name.split()[-1]: target for name, target in links}
        self.assertEqual([targets.pop(n) for n in '012'], ['/dev/null'] * 3)
        # Its own text may be open.
        self.assertLessEqual(set(targets.values()), {str(self.scratch / 'y2-platform')})
        self.finish()

    def test_also_after_a_session_that_failed(self):
        self.serve('exit 1\n')
        self.assertEqual(self.run_session()[0], 1)
        self.finish()
        self.assertEqual(self.log(), ['server', 'repair data-owner repair music --wait', 'repaired'])

    def test_the_servers_exit_code_is_passed_on(self):
        for repairs, (body, code) in enumerate((('exit 0', 0), ('exit 7', 7), ('exit 255', 255),
                                                ('kill -TERM $$', 143)), 1):
            self.serve(body + '\n')
            self.assertEqual(self.run_session()[0], code, body)
            self.finish(repairs)

    def test_without_the_mark_nothing_is_repaired(self):
        self.run_session()
        self.finish()
        self.mark.unlink()
        self.serve('exit 7\n')
        self.assertEqual(self.run_session()[0], 7)
        self.until('a process is left', lambda: not self.processes())
        self.assertEqual(self.log().count('repaired'), 1)
        self.assertEqual(self.log()[-1], 'server')

    def test_two_sessions_leave_no_process_behind(self):
        for _ in range(2):
            self.assertEqual(self.run_session(), (0, b'a song'))
        repair = 'repair data-owner repair music --wait'
        self.until('nothing is repaired', lambda: self.log().count(repair) == 2)
        # One for each, and nothing that waits for them.
        self.until('more than the repairs', lambda: len(
            [line for line in self.processes() if b'sleep' not in line]) == 2)
        self.finish(2)


if __name__ == '__main__':
    unittest.main()
