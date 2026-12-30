"""tools/update/over_ssh.py against a player made of a folder, a stand-in `ssh` and a stand-in `y2-platform`."""
import contextlib
import ctypes.util
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from tests.test_platform_update import root_image
from tools.build.bootimage import pack
from tools.update import over_ssh, package

# Runs the script here. A file `cut` holds how many bytes of its input still arrive before the line breaks.
SSH = '''#!/bin/sh
for script; do :; done
echo "$script" >>"$AT/asked"
if [ -s "$AT/cut" ] && case "$script" in *flock*) ;; *) false;; esac; then
    n=$(head -n 1 "$AT/cut"); sed -i.bak 1d "$AT/cut"
    head -c "$n" | sh -c "$script"; exit 255
fi
exec sh -c "$script"
'''
PLATFORM = '''#!/bin/sh
state() {
    printf '{"state": "%s", "sequence": %s, "manifest_sha256": "%s", "failure": %s}' "$1" "$2" "$3" "${4:-null}" \\
        >"$AT/state"
}
case "$2" in
status) cat "$AT/state" ;;
stage) [ ! -f "$AT/refuse" ] || { echo '{"state": "Failed", "failure": "invalid signature"}'; exit 1; }
    cp -R "$4" "$AT/queued"; state Queued 23101 "$(sha256sum <"$4/manifest.json" | cut -d' ' -f1)"; cat "$AT/state" ;;
apply) echo applied >>"$AT/applied"; echo b >>"$AT/boot"
    if [ -f "$AT/bad" ]; then state RolledBack 23101 x '"health_timeout"'
    elif [ -f "$AT/cutoff" ] && [ "$(wc -l <"$AT/applied")" -eq 1 ]; then :
    elif [ -f "$AT/silent" ]; then state RollbackPending 23101 x '"new system did not confirm health"'
    else state Acknowledged 23101 x; sed -i.bak s/23100/23101/ "$AT/etc/y2linux/update-compat.json"; fi ;;
reboot) echo restarted >>"$AT/restarted"; echo c >>"$AT/boot"
    state RolledBack 23101 x '"new system did not confirm health"' ;;
esac
'''


PARTS = ('usr/sbin/mogrix-appd', 'usr/lib/libfreeaptx.so.0', 'usr/share/reborn/lastfm-api.json',
         'usr/share/y2linux/report-upload.json', 'usr/bin/ponticello-pull')
OWNER = '''Host y2
    HostName 100.64.0.9
    Port 2222
    ProxyCommand nc %h %p
    HostKeyAlias player
Host *
    User somebody
    ForwardAgent yes
    ForwardX11 yes
    LocalForward 8080 localhost:80
    RemoteForward 9090 localhost:90
    DynamicForward 1080
    Tunnel yes
    GSSAPIDelegateCredentials yes
    PermitLocalCommand yes
    LocalCommand echo hello
    RemoteCommand top
    RequestTTY force
    SessionType none
    StdinNull yes
    ForkAfterAuthentication yes
    ControlMaster auto
    ControlPath ~/.ssh/%C
'''
WANTED = {'forwardagent': 'no', 'forwardx11': 'no', 'clearallforwardings': 'yes', 'localforward': None,
          'remoteforward': None, 'dynamicforward': None, 'tunnel': 'false', 'gssapidelegatecredentials': 'no',
          'permitlocalcommand': 'no', 'remotecommand': None, 'requesttty': 'false', 'sessiontype': 'default',
          'stdinnull': 'no', 'forkafterauthentication': 'no', 'controlmaster': 'false', 'controlpath': None,
          'identitiesonly': 'yes'}


def write(path, content, mode=0o644):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content if isinstance(content, bytes) else content.encode())
    path.chmod(mode)


@unittest.skipUnless(shutil.which('ssh'), 'needs ssh')
class OwnersSettings(unittest.TestCase):
    def test_the_owners_ssh_settings_find_the_player_and_give_it_nothing_else(self):
        with tempfile.NamedTemporaryFile('w', suffix='.config') as config:
            config.write(OWNER)
            config.flush()
            line = over_ssh.Player('y2', ['-F', config.name, *over_ssh.options('key', None, None)]).line
            said = subprocess.run([line[0], '-G', *line[1:]], capture_output=True, text=True, check=True).stdout
        found = dict(row.partition(' ')[::2] for row in said.splitlines())
        self.assertEqual({k: found.get(k) for k in ('user', 'hostname', 'port', 'proxycommand', 'hostkeyalias')},
                         {'user': 'root', 'hostname': '100.64.0.9', 'port': '2222', 'proxycommand': 'nc %h %p',
                          'hostkeyalias': 'player'})
        for name, value in WANTED.items():
            self.assertEqual(found.get(name), value, name)


@unittest.skipUnless(shutil.which('flock') and shutil.which('setsid') and ctypes.util.find_library('sodium'),
                     'needs flock, setsid and libsodium')
class OverSsh(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.at, self.folder = self.root / 'player', self.root / 'image'
        self.key = self.root / 'secret/key'
        public = package.keygen(self.key)
        self.trust(public)
        for path, content in {'etc/y2linux/update-compat.json': '{"schema": 2, "sequence": 23100}',
                              'etc/y2linux/versions.json': '{"release_version": "v", "build_git_commit": "abc"}',
                              'run/y2/power.json': '{"battery": {"percent": 60, "charging": false}}',
                              'run/y2/activity.lock': '', 'boot': 'a\n', 'state': '{"state": "Idle"}'}.items():
            write(self.at / path, content)
        for path in ('data/updates', 'media/internal'):
            (self.at / path).mkdir(parents=True)
        write(self.root / 'bin/ssh', SSH, 0o755)
        write(self.root / 'bin/y2-platform', PLATFORM, 0o755)
        for patch in (mock.patch.dict(os.environ, AT=str(self.at), PATH=f'{self.root}/bin:{os.environ["PATH"]}'),
                      mock.patch.object(over_ssh.time, 'sleep', lambda _: None)):
            patch.start()
            self.addCleanup(patch.stop)
        self.image()
        self.player = over_ssh.Player('y2', at=str(self.at))
        real = self.player.run
        self.player.run = lambda script, *a, **k: real(
            script.replace('/proc/sys/kernel/random/boot_id', f'{self.at}/boot'), *a, **k)

    def trust(self, public, **more):
        write(self.at / 'etc/y2linux/update-trust.json', json.dumps({'schema': 1, 'keys': [{
            'id': 'k', 'purpose': 'release', 'status': 'active', 'public_key_hex': public, 'minimum_sequence': 22901,
            'maximum_sequence': 2**31 - 1, 'allow_downgrade': False, **more}]}))

    def has(self, *paths, asks=True):
        """Private parts on the player, whose system knows the question or is from before it."""
        for path in paths:
            write(self.at / path, 'x')
        if asks:
            write(self.at / 'etc/y2linux/versions.json', '{"release_version": "v", "carries": []}')

    def image(self, sequence=23101, files=()):
        inside = dict.fromkeys(files, b'x')
        if 'usr/sbin/mogrix-appd' in inside:
            inside['usr/bin/reborn'] = b'\0/run/mogrix/appd.sock\0'
        files = {'Y2ROOT.img': root_image(os.urandom(300000), files=inside), 'BOOTIMG.img': pack(b'k' * 5000, b'r' * 5000),
                 'RECOVERY.img': pack(b'k' * 5000, b'r' * 5000, recovery=True),
                 'metadata/versions.json': json.dumps(dict(
                     release_version='v2', kernel_version='6', rootfs_version='r', build_git_commit='1' * 40,
                     reborn_source_commit='2' * 40, update_sequence=sequence)).encode()}
        for name, content in files.items():
            write(self.folder / name, content)
        write(self.folder / 'SHA256SUMS', ''.join(
            f'{hashlib.sha256(content).hexdigest()}  {name}\n' for name, content in files.items()))

    def install(self, *more, answer=None):
        return self.command('install', *more, answer=answer)

    def command(self, action, *more, answer=None):
        said = io.StringIO()
        with mock.patch.object(over_ssh, 'Player', lambda *_: self.player), \
                mock.patch('builtins.input', lambda _: answer), \
                contextlib.redirect_stdout(said), contextlib.redirect_stderr(said):
            code = over_ssh.main([action, 'y2', str(self.folder), '--key', str(self.key), '--key-id', 'k', *more])
        return code, said.getvalue()

    def refused(self, words, action='check'):
        code, said = self.command(action, '--yes')
        self.assertEqual(code, 1, said)
        self.assertIn(words, said)
        self.assertFalse((self.at / 'applied').exists())
        self.assertFalse(list((self.at / 'media/internal').rglob('*.gz')))

    def test_an_update_from_the_folder_to_the_confirmed_image(self):
        code, said = self.install(answer='yes')
        self.assertEqual(code, 0, said)
        self.assertIn('updated: the player runs', said)
        self.assertLess(said.index('RESTARTS THE PLAYER'), said.index('updated'))
        self.assertEqual(sorted(path.name for path in (self.at / 'queued').iterdir()),
                         ['bootimg.img.gz', 'manifest.json', 'manifest.sig', 'recovery.img.gz', 'rootfs.ext4.gz'])
        self.assertFalse((self.at / 'media/internal/.y2-update').exists())

    def test_a_check_signs_but_changes_nothing_on_the_player(self):
        code, said = self.command('check')
        self.assertEqual(code, 0, said)
        self.assertIn('the player would take it', said)
        self.assertFalse(list((self.at / 'media/internal').iterdir()))
        self.assertFalse((self.at / 'queued').exists())

    def test_the_status_says_which_image_runs_and_how_the_last_update_ended(self):
        write(self.at / 'state', '{"state": "RolledBack", "failure": "interrupted update"}')
        code, said = self.command('status')
        self.assertEqual(code, 0)
        self.assertIn('the player runs v, number 23100', said)
        self.assertIn('last update: RolledBack, interrupted update', said)

    def test_the_key_never_reaches_the_player(self):
        self.install('--yes')
        secret = self.key.read_bytes()
        for path in [*self.at.rglob('*'), *(self.root / 'image-update').rglob('*')]:
            if path.is_file():
                content = path.read_bytes()
                self.assertNotIn(secret[:32], content, path)
                self.assertNotIn(secret[:32].hex().encode(), content, path)
        self.assertNotIn(str(self.key), (self.at / 'asked').read_text())

    def test_without_a_yes_nothing_restarts_and_the_next_run_goes_on_from_there(self):
        code, said = self.install(answer='')
        self.assertEqual(code, 1)
        self.assertIn('Not restarted', said)
        self.assertFalse((self.at / 'applied').exists())
        (self.at / 'asked').unlink()
        code, said = self.install(answer='yes')
        self.assertEqual(code, 0, said)
        self.assertNotIn('flock', (self.at / 'asked').read_text())

    def test_a_broken_copy_goes_on_where_it_stopped(self):
        write(self.at / 'cut', '10\n5\n')
        code, said = self.install('--yes')
        self.assertEqual(code, 0, said)
        self.assertEqual(said.count('going on at'), 2, said)

    def test_a_damaged_copy_is_made_anew(self):
        first = self.root / 'first'
        write(first, b'x' * 5000)
        write(self.at / 'copy', b'y' * 3000)
        over_ssh.copy(self.player, first, self.at / 'copy')
        self.assertEqual((self.at / 'copy').read_bytes(), b'x' * 5000)

    def test_a_line_that_stays_broken_ends_it(self):
        write(self.at / 'cut', '0\n' * 40)
        code, said = self.install('--yes')
        self.assertEqual((code, said.count('trying again')), (1, 19), said)
        self.assertFalse((self.at / 'queued').exists())

    def test_an_image_that_does_not_work_is_told(self):
        write(self.at / 'bad', '')
        code, said = self.install('--yes')
        self.assertEqual(code, 1)
        self.assertIn('not updated (health_timeout): the player runs v, number 23100', said)

    def test_an_updated_player_without_internal_storage_is_still_told(self):
        write(self.root / 'bin/df', '''#!/bin/sh
[ -f "$AT/applied" ] || exec /usr/bin/env PATH=/usr/bin:/bin df "$@"
echo 'Filesystem 1024-blocks Used Available Capacity Mounted on'; exit 1
''', 0o755)
        code, said = self.install('--yes')
        self.assertEqual(code, 0, said)
        self.assertIn('updated: the player runs', said)
        write(self.at / 'state', '{"state": "Idle"}')
        self.image(23102)
        code, said = self.command('check')
        self.assertEqual(code, 1)
        self.assertIn('Internal Storage is not there', said)

    def test_an_image_that_never_confirms_itself_is_sent_back_by_a_restart(self):
        write(self.at / 'silent', '')
        code, said = self.install('--yes')
        self.assertEqual(code, 1)
        self.assertEqual((self.at / 'restarted').read_text(), 'restarted\n')
        self.assertIn('not updated (new system did not confirm health): the player runs v, number 23100', said)

    def test_a_power_cut_before_the_install_leaves_the_package_for_the_next_run(self):
        write(self.at / 'cutoff', '')
        code, said = self.install('--yes')
        self.assertEqual(code, 1)
        self.assertIn('not installed: the player started again', said)
        write(self.at / 'media/internal/.y2-update/x/rootfs.ext4.gz', 'deleted, but the cut came before the disk knew')
        code, said = self.install('--yes')
        self.assertEqual(code, 0, said)
        self.assertNotIn('copying', said)
        self.assertFalse((self.at / 'media/internal/.y2-update').exists())

    def test_what_the_player_would_refuse_is_refused_before_the_copy(self):
        power, state = self.at / 'run/y2/power.json', self.at / 'state'
        write(power, '{"battery": {"percent": 49, "charging": false}}')
        self.refused('the battery is at 49 %')
        write(power, '{"battery": {"percent": 3, "status": "Charging"}}')
        for now, words in (('{"state": "Installing"}', 'under way on the player (Installing)'),
                           ('{"state": "Idle", "download": {"state": "Staging"}}', 'downloading or checking'),
                           ('{"state": "Queued", "sequence": 9}', 'under way')):
            write(state, now)
            self.refused(words)
        write(state, '{"state": "Queued", "sequence": 23101, "manifest_sha256": "other"}')
        self.refused('another package with this number')
        write(state, '{"state": "Idle"}')
        write(self.at / 'data/updates/accepted.json', '{"sequence": 23101, "current_sequence": 23100}')
        self.refused('the player had 23101 already')

    def test_a_loss_is_named_and_needs_a_yes(self):
        self.has(*PARTS)
        self.image(files=[path for path in PARTS if 'appd' not in path])
        self.refused('the player has the app launcher (installed apps can no longer be opened), this image has not')
        self.assertFalse((self.at / 'queued').exists())
        # How to go on on purpose, as one line to copy: from the folder's own script no option gets through.
        with mock.patch.object(sys, 'argv', ['tools/update/over_ssh.py', 'install', 'y2', 'my image', '--key', 'k']):
            code, said = self.install()
        self.assertEqual(code, 1, said)
        line = f"{sys.executable} tools/update/over_ssh.py install y2 'my image' --key k --accept-loss"
        self.assertIn(f'To send it all the same, from {os.getcwd()}:\n{line}\n', said)
        code, said = self.install('--accept-loss', '--yes')
        self.assertEqual(code, 0, said)
        self.assertIn(' --accept-loss >', (self.at / 'asked').read_text())

    def test_a_loss_that_waits_on_the_player_needs_the_yes_too(self):
        self.has(*PARTS, asks=False)
        self.image()
        self.assertEqual(self.command('check', '--accept-loss')[0], 0)
        made, = self.root.rglob('manifest.json')
        write(self.at / 'state', json.dumps({'state': 'Queued', 'sequence': 23101,
                                             'manifest_sha256': over_ssh.digest(made)}))
        self.refused('the player has the app launcher', action='install')
        code, said = self.command('check', '--accept-loss')
        self.assertEqual(code, 0, said)

    def test_an_image_from_before_the_list_is_looked_into(self):
        self.has(*PARTS)
        self.image(files=PARTS)
        self.assertNotIn('carries', (self.folder / 'metadata/versions.json').read_text())
        code, said = self.install('--yes')
        self.assertEqual(code, 0, said)
        self.assertNotIn('--accept-loss', (self.at / 'asked').read_text())
        manifest = json.loads((self.at / 'queued/manifest.json').read_text())
        self.assertEqual(manifest['carries'], ['launcher', 'aptx', 'lastfm', 'reports', 'sync'])

    def test_a_player_that_does_not_know_the_question_is_not_given_the_answer(self):
        self.has(*PARTS, asks=False)
        code, said = self.install('--accept-loss', '--yes')
        self.assertEqual(code, 0, said)
        self.assertNotIn('--accept-loss', (self.at / 'asked').read_text())

    def test_a_player_that_does_not_say_how_updates_stand_is_left_alone(self):
        write(self.at / 'state', '')
        self.refused('does not say how updates stand')

    def test_the_limits_are_those_of_the_player(self):
        source = (Path(over_ssh.__file__).parents[2] /
                  'platform/crates/y2-platform/src/commands/service/update.rs').read_text()
        self.assertIn('const RESERVE: i128 = 96 * 1024 * 1024;', source)
        self.assertIn(f'const MINIMUM_PERCENT: i64 = {over_ssh.HALF};', source)
        self.assertEqual(over_ssh.RESERVE, 96 * 1024 * 1024)

    def test_a_key_the_player_does_not_take_signs_nothing(self):
        self.trust('00' * 32)
        self.refused('not the one the player knows as k')
        self.trust(package.public_half(self.key).hex(), minimum_sequence=30000)
        self.refused('the player takes 30000 to')
        self.trust(package.public_half(self.key).hex(), status='revoked')
        self.refused('not active')
        self.assertFalse((self.root / 'image-update/package').exists())

    def test_a_package_the_player_refuses_is_removed_again(self):
        write(self.at / 'refuse', '')
        self.refused('invalid signature', 'install')
        self.assertFalse((self.at / 'media/internal/.y2-update').exists())

    def test_a_package_is_signed_again_for_another_key_of_the_same_name(self):
        self.command('check')
        made = self.root / 'image-update/package/manifest.sig'
        first = made.read_bytes()
        self.command('check')
        self.assertEqual(made.read_bytes(), first)
        self.key = self.root / 'secret/second'
        self.trust(package.keygen(self.key))
        self.assertEqual(self.command('check')[0], 0)
        self.assertNotEqual(made.read_bytes(), first)

    def test_two_runs_do_not_work_on_one_package_at_once(self):
        write(self.root / 'image-update/lock', '')
        with (self.root / 'image-update/lock').open() as other:
            fcntl.flock(other, fcntl.LOCK_EX)
            self.refused('another run is at work')
        self.assertEqual(self.command('check')[0], 0)

    def test_too_little_room_is_told_with_its_numbers(self):
        with mock.patch.object(over_ssh, 'RESERVE', 2**50):
            self.refused('MB free, the update needs')

    def test_only_an_image_as_it_was_packaged_is_sent(self):
        write(self.folder / 'BOOTIMG.img', b'other')
        self.refused('BOOTIMG.img is not the file that was packaged')
        sums = self.folder / 'SHA256SUMS'
        sums.write_text(''.join(line for line in sums.read_text().splitlines(True) if 'RECOVERY' not in line))
        self.refused('has no RECOVERY.img')


if __name__ == '__main__':
    unittest.main()
