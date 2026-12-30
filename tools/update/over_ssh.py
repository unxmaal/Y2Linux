#!/usr/bin/env python3
"""Update a player over SSH with a finished image: sign, copy, stage, restart, and see which image runs.

Runs where the signing key is. The key only makes the signature: it never leaves this computer.
"""
# SPDX-License-Identifier: GPL-2.0-only
import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.update import package, parts

IMAGES = ('Y2ROOT.img', 'BOOTIMG.img', 'RECOVERY.img', 'metadata/versions.json')
UPLOADS = '/media/internal/.y2-update'  # beside music/, so no computer and no scan sees it
RESERVE, HALF = 96 * 1024 * 1024, 50  # RESERVE and MINIMUM_PERCENT of the player's update.rs
LOST = {'launcher': 'the app launcher (installed apps can no longer be opened)', 'aptx': 'aptX',
        'lastfm': 'the Last.fm key', 'reports': 'the key that uploads error reports',
        'sync': 'Sync Music (what is synced stays)'}
FACTS = {'trust': '/etc/y2linux/update-trust.json', 'compat': '/etc/y2linux/update-compat.json',
         'versions': '/etc/y2linux/versions.json', 'accepted': '/data/updates/accepted.json',
         'power': '/run/y2/power.json'}

# The owner's ssh settings may say how the player is reached, not lend it their agent or change how a command runs.
ALONE = [f'-o{name}' for name in (
    'ForwardAgent=no', 'ForwardX11=no', 'ClearAllForwardings=yes', 'GSSAPIDelegateCredentials=no',
    'PermitLocalCommand=no', 'RemoteCommand=none', 'RequestTTY=no', 'SessionType=default', 'StdinNull=no',
    'ForkAfterAuthentication=no', 'ControlMaster=no', 'ControlPath=none')]


class Refused(Exception):
    """Nothing on the player was changed that a later run does not clean up."""


class Lost(Exception):
    """The connection broke, or the player does not answer."""


def digest(path):
    with open(path, 'rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


class Player:
    def __init__(self, host, options=(), at=''):
        self.line = ['ssh', '-oBatchMode=yes', '-oConnectTimeout=10', '-oServerAliveInterval=5',
                     '-oServerAliveCountMax=3', *ALONE, *options,
                     host if '@' in host else 'root@' + host]
        self.at = at  # a folder in front of every path, for tests

    def run(self, script, stdin=subprocess.DEVNULL, timeout=60):
        """What the script prints; its exit code decides, 255 is SSH's own."""
        try:
            done = subprocess.run([*self.line, script], stdin=stdin, capture_output=True, timeout=timeout)
        except subprocess.TimeoutExpired:
            raise Lost('no answer') from None
        said = done.stderr.decode(errors='replace').strip()
        if done.returncode == 255:
            raise Lost(said or 'connection lost')
        if done.returncode:
            raise Refused(f'on the player: {said or done.stdout.decode(errors="replace").strip()}')
        return done.stdout.decode(errors='replace')

    def facts(self):
        script = ''.join(f'echo "@@{name}"; cat {self.at}{path} 2>/dev/null; echo; ' for name, path in FACTS.items())
        script += 'echo @@carries; ' + ''.join(
            f'[ -z "$(ls -d {self.at}/{path} 2>/dev/null)" ] || echo {part}; ' for part, path in parts.PARTS.items())
        script += ('echo @@status; y2-platform update status; echo; echo @@boot; cat /proc/sys/kernel/random/boot_id; '
                   f'for v in data media/internal; do echo "@@$v"; df -Pk {self.at}/$v | tail -n 1; done; echo @@old; '
                   f'cd {self.at}/data/updates && du -sk pending current previous.ext4.gz previous-bootimg.gz '
                   '2>/dev/null; :')
        said = dict(part.split('\n', 1) for part in self.run(script).split('@@')[1:])
        found = {name: read(said.get(name)) for name in (*FACTS, 'status')}
        found['boot'], found['carries'] = said['boot'].strip(), said['carries'].split()
        for volume in ('data', 'media/internal'):
            row = said[volume].split()
            there = len(row) == 6 and row[3].isdigit()  # else only the heading: not mounted
            found[volume] = {'free': int(row[3]) * 1024 if there else 0,
                             'mounted': there and (self.at != '' or row[-1] == '/' + volume)}
        found['old'] = sum(int(line.split()[0]) for line in said['old'].splitlines() if line.strip()) * 1024
        return found


def options(identity, port, known_hosts):
    return [*(('-i', str(identity), '-oIdentitiesOnly=yes') if identity else ()), *(('-p', str(port)) if port else ()),
            *((f'-oUserKnownHostsFile={known_hosts}',) if known_hosts else ())]


def read(text):
    try:
        found = json.loads(text)
    except (TypeError, ValueError):
        return {}
    return found if isinstance(found, dict) else {}


def image(folder):
    """The versions of a finished image folder whose files are as they were packaged."""
    sums = dict(reversed(line.split('  ', 1)) for line in (folder / 'SHA256SUMS').read_text().splitlines())
    if 'RECOVERY.img' not in sums:
        raise Refused(f'{folder} has no RECOVERY.img: an image packaged before that was added cannot be sent')
    for name in IMAGES:
        if digest(folder / name) != sums.get(name):
            raise Refused(f'{folder / name} is not the file that was packaged')
    return json.loads((folder / 'metadata/versions.json').read_text())


def check_key(key, key_id, sequence, trust):
    """The player's own trust file decides, not a copy of it here."""
    entry = package.trusted_key(trust, key_id)
    if package.public_half(key).hex() != entry['public_key_hex']:
        raise Refused(f'the key given is not the one the player knows as {key_id}')
    if not entry['minimum_sequence'] <= sequence <= entry['maximum_sequence']:
        raise Refused(f'the player takes {entry["minimum_sequence"]} to {entry["maximum_sequence"]} from '
                      f'{key_id}, this image is {sequence}')


def installed(facts):
    return max(facts['compat'].get('sequence', 0), facts['accepted'].get('sequence', 0),
               facts['accepted'].get('current_sequence', 0))


def check_player(facts, sequence):
    """What the player would refuse later, before anything is copied."""
    if not facts['compat']:
        raise Refused('this is no player with Y2Linux')
    if sequence <= installed(facts):
        raise Refused(f'the player had {installed(facts)} already, this image is {sequence}: an update needs a '
                      'higher number (build.py --image-number)')
    state, download = facts['status'].get('state'), facts['status'].get('download') or {}
    if not state:
        raise Refused('the player does not say how updates stand')
    if state not in ('Idle', 'Acknowledged', 'RolledBack', 'Failed'):
        raise Refused(f'an update is under way on the player ({state}); y2-platform update cancel ends a waiting one')
    if download.get('state') in ('Staging', 'Checking'):
        raise Refused('the player is downloading or checking an update; try again when it is done')
    check_power(facts)


def check_power(facts):
    battery = facts['power'].get('battery') or {}
    if not (battery.get('charging') or battery.get('status') in ('Charging', 'Full')
            or (battery.get('percent') or 0) >= HALF):
        raise Refused(f'the battery is at {battery.get("percent", "?")} %: plug the charger in, or charge it to '
                      f'{HALF} %')


def check_space(facts, manifest):
    parts = manifest['payloads'].values()
    size = sum(part['bytes'] for part in parts)
    backup = manifest['payloads']['rootfs']['raw_bytes'] // 4
    if not facts['media/internal']['mounted']:
        raise Refused('Internal Storage is not there')
    for volume, need, has in (('Internal Storage', size + RESERVE, facts['media/internal']['free']),
                              ('the system storage', size + backup + RESERVE, facts['data']['free'] + facts['old'])):
        if has < need:
            raise Refused(f'{volume} has {has >> 20} MB free, the update needs {need >> 20} MB')


def signed(folder, versions, key, key_id, work, notes=''):
    """The package of this image in work; one made before from the same files is used again."""
    record = work / 'made-from'
    made = f'carries {digest(folder / "SHA256SUMS")} {key_id} {package.public_half(key).hex()} {notes}'
    if not record.is_file() or record.read_text() != made:
        for name in ('package', 'made-from'):
            path = work / name
            shutil.rmtree(path) if path.is_dir() else path.unlink(missing_ok=True)
        work.mkdir(mode=0o700, parents=True, exist_ok=True)
        package.build(folder / 'Y2ROOT.img', versions, work / 'package', key, key_id, versions['update_sequence'],
                      rollback_allowed=True, bootimg=folder / 'BOOTIMG.img', recovery=folder / 'RECOVERY.img',
                      notes=notes)
        record.write_text(made)
    return work / 'package', json.loads((work / 'package/manifest.json').read_text())


def running(facts):
    versions = facts['versions']
    return (f'{versions.get("release_version")}, number {facts["compat"].get("sequence")}, built from '
            f'{str(versions.get("build_git_commit"))[:8]} and {str(versions.get("reborn_source_commit"))[:8]}')


def prepared(a, player):
    """Everything that can be refused before the player is touched: its facts, the signed package, its name, and
    whether the player has it already."""
    versions = image(a.folder)
    sequence, facts = versions['update_sequence'], player.facts()
    print(f'on the player: {running(facts)}')
    print(f'to install:    {versions["release_version"]}, number {sequence}')
    work = a.work or a.folder.parent / (a.folder.name + '-update')
    work.mkdir(mode=0o700, parents=True, exist_ok=True)
    a.lock = (work / 'lock').open('w')  # held until this process ends
    try:
        fcntl.flock(a.lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        raise Refused(f'another run is at work with {work}') from None
    (work / 'trust.json').write_text(json.dumps(facts['trust']))
    check_key(a.key, a.key_id, sequence, work / 'trust.json')
    waiting = facts['status'].get('state') == 'Queued' and facts['status'].get('sequence') == sequence
    if not waiting:
        check_player(facts, sequence)
    folder, manifest = signed(a.folder, versions, a.key, a.key_id, work, a.notes)
    name = digest(folder / 'manifest.json')
    if waiting and facts['status'].get('manifest_sha256') != name:
        raise Refused('another package with this number waits on the player: y2-platform update cancel')
    lost = [part for part in facts['carries'] if part not in manifest['carries']]
    if lost and not a.accept_loss:
        raise Refused(f'the player has {", ".join(LOST[part] for part in lost)}, this image has not.\n'
                      f'To send it all the same, from {Path.cwd()}:\n'
                      + shlex.join([sys.executable, *sys.argv, '--accept-loss']))
    if not waiting:
        # A system from before the question has no such option and does not ask.
        a.accept_loss = bool(lost) and 'carries' in facts['versions']
        check_space(facts, manifest)
    return facts, folder, manifest, name, waiting


def copy(player, source, target, tries=20, pause=5):
    """One file, going on where a broken connection left it; its hash decides."""
    size, wanted, fresh = source.stat().st_size, digest(source), True
    while True:
        try:
            has = int(player.run(f'[ ! -f {target} ] || wc -c <{target}').strip() or 0)
            if has < size:
                if has:
                    print(f'  {source.name}: going on at {has * 100 // size} %')
                with source.open('rb') as stream:
                    stream.seek(has)
                    # The shared lock keeps the player from falling asleep over the copy.
                    player.run(f'flock -s {player.at}/run/y2/activity.lock cat >>{target}', stream, timeout=7200)
            if player.run(f'sha256sum <{target}', timeout=600).split()[0] == wanted:
                return
            player.run(f'rm -f {target}')
            if not fresh:
                raise Refused(f'{source.name} arrives damaged')
            fresh = False
        except Lost as error:
            tries -= 1
            if tries <= 0:
                raise
            print(f'  {error}; trying again')
            time.sleep(pause)


def upload(player, folder, name):
    top = player.at + UPLOADS
    target = f'{top}/{name}'
    # Another package's rest is only in the way.
    player.run(f'umask 077; mkdir -p {target} && cd {top} && for d in *; do [ "$d" = {name} ] || rm -rf "./$d"; done')
    for path in sorted(folder.iterdir()):
        print(f'copying {path.name}, {path.stat().st_size / 1e6:.1f} MB')
        copy(player, path, f'{target}/{path.name}')
    return target


def stage(player, target, pause=3, limit=900, accept_loss=False):
    """Checked and queued by the player itself, in its own session: a lost connection does not end it."""
    answer, more = f'{player.at}/run/y2/over-ssh', ' --accept-loss' * accept_loss
    player.run(f'rm -f {answer}.*; setsid sh -c "y2-platform update stage --package {target}{more} >{answer}.out 2>&1; '
               f'echo \\$? >{answer}.rc" </dev/null >/dev/null 2>&1 &')
    until = time.monotonic() + limit
    while time.monotonic() < until:
        time.sleep(pause)
        try:
            if code := player.run(f'cat {answer}.rc 2>/dev/null || :').strip():
                said = read(player.run(f'cat {answer}.out'))
                if code != '0':
                    raise Refused(f'the player refuses the package: {said.get("failure", "no reason given")}')
                return
        except Lost:
            pass
    raise Lost('the player has not finished checking the package')


def follow(player, boot, sequence, limit=2400, pause=5):
    """Until the new image has confirmed itself, or the player went back to the one before."""
    until, told, asked = time.monotonic() + limit, None, None
    while time.monotonic() < until:
        time.sleep(pause)
        try:
            facts = player.facts()
        except (Lost, Refused, LookupError):
            continue
        state = facts['status'].get('state')
        if facts['boot'] == boot:
            continue
        if state == 'Acknowledged' and facts['compat'].get('sequence') == sequence:
            print(f'updated: the player runs {running(facts)}')
            return True
        if state == 'RollbackPending' and facts['boot'] != asked:
            asked = facts['boot']
            print('the new image runs but did not confirm itself; restarting the player to put the old one back')
            until = time.monotonic() + limit
            try:
                player.run('y2-platform shutdown reboot --reason update')
            except (Lost, Refused):
                pass
            continue
        if state == 'Queued':
            print(f'not installed: the player started again before the installation began and runs {running(facts)}.\n'
                  'The package still waits on it; run this again.')
            return False
        if state in ('Failed', 'RolledBack', 'RescueRequired'):
            why = facts['status'].get('failure') or 'no reason given'
            print(f'not updated ({why}): the player runs {running(facts)}')
            return False
        if state != told:
            told = state
            print(f'the player is back and checks itself ({state})')
    print('the player has not answered: it may be out of reach after the restart (Wi-Fi off, Tailscale not set to stay '
          'on), or off: then press Power. An image that does not start goes back by itself within half an hour. Ask '
          'again with "status".')
    return False


def install(a, player):
    facts, folder, manifest, name, waiting = prepared(a, player)
    try:
        if waiting:
            print('the player has this package already, checked')
        else:
            target = upload(player, folder, name[:16])
            print('the player checks the package')
            stage(player, target, accept_loss=a.accept_loss)
    except Refused:
        player.run(f'rm -rf {player.at}{UPLOADS}')
        raise
    player.run(f'rm -rf {player.at}{UPLOADS}; sync')
    print('\nNEXT STEP RESTARTS THE PLAYER. Music stops; it installs for a minute or a few and starts again by '
          'itself.\nIf the new image does not work it goes back to the one it has now.')
    if not a.yes and input('Type yes to go on: ').strip().lower() != 'yes':
        print('Not restarted. The package waits on the player; run this again to install it, or there: '
              'y2-platform update cancel')
        return False
    check_power(player.facts())
    try:
        player.run('y2-platform update apply', timeout=180)
    except Lost:
        pass  # the restart takes the connection with it
    return follow(player, facts['boot'], manifest['sequence'])


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('action', choices=('status', 'check', 'install'))
    p.add_argument('host', help='the player: a name or address, root@ is added')
    p.add_argument('folder', type=Path, nargs='?', help='the finished image, what build.py --package made')
    p.add_argument('--key', type=Path, help='the private signing key (0600, outside every repository)')
    p.add_argument('--key-id', help="its name in the player's trust file")
    p.add_argument('--identity', type=Path, help='SSH key for the player')
    p.add_argument('--known-hosts', type=Path, help="file with the player's host key")
    p.add_argument('--port', type=int)
    p.add_argument('--work', type=Path, help='folder for the signed package (default: FOLDER-update)')
    p.add_argument('--notes', default='', help='what is new, for the Software Update page')
    p.add_argument('--accept-loss', action='store_true',
                   help='send an image that lacks private parts the player has; without it they are named')
    p.add_argument('--yes', action='store_true', help='restart the player without asking')
    a = p.parse_args(argv)
    if a.action != 'status' and not (a.folder and a.key and a.key_id):
        p.error(f'{a.action} needs FOLDER, --key and --key-id')
    player = Player(a.host, options(a.identity, a.port, a.known_hosts))
    try:
        if a.action == 'install':
            return 0 if install(a, player) else 1
        if a.action == 'check':
            prepared(a, player)
            print('the player would take it')
            return 0
        facts = player.facts()
        status = facts['status']
        print(f'the player runs {running(facts)}\nlast update: {status.get("state")}'
              + (f', {status["failure"]}' if status.get('failure') else ''))
        return 0
    except (Refused, Lost, ValueError, LookupError, RuntimeError, OSError) as error:
        print(f'STOPPED: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.stdout.reconfigure(line_buffering=True)
    sys.exit(main())
