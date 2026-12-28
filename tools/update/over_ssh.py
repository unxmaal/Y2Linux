#!/usr/bin/env python3
"""Ask a player over SSH which image it runs, and whether it would take a finished image as an update.

Runs where the signing key is. The key only makes the signature: it never leaves this computer.
"""
# SPDX-License-Identifier: GPL-2.0-only
import argparse
import fcntl
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.update import package

IMAGES = ('Y2ROOT.img', 'BOOTIMG.img', 'RECOVERY.img', 'metadata/versions.json')
RESERVE, HALF = 96 * 1024 * 1024, 50  # RESERVE and MINIMUM_PERCENT of the player's update.rs
FACTS = {'trust': '/etc/y2linux/update-trust.json', 'compat': '/etc/y2linux/update-compat.json',
         'versions': '/etc/y2linux/versions.json', 'accepted': '/data/updates/accepted.json',
         'power': '/run/y2/power.json'}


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
                     '-oServerAliveCountMax=3', '-oForwardX11=no', *options,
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
        script += ('echo @@status; y2-platform update status; echo; echo @@boot; cat /proc/sys/kernel/random/boot_id; '
                   f'for v in data media/internal; do echo "@@$v"; df -Pk {self.at}/$v | tail -n 1; done; echo @@old; '
                   f'cd {self.at}/data/updates && du -sk pending current previous.ext4.gz previous-bootimg.gz '
                   '2>/dev/null; :')
        parts = dict(part.split('\n', 1) for part in self.run(script).split('@@')[1:])
        found = {name: read(parts.get(name)) for name in (*FACTS, 'status')}
        found['boot'] = parts['boot'].strip()
        for volume in ('data', 'media/internal'):
            row = parts[volume].split()
            found[volume] = {'free': int(row[3]) * 1024, 'mounted': self.at != '' or row[-1] == '/' + volume}
        found['old'] = sum(int(line.split()[0]) for line in parts['old'].splitlines() if line.strip()) * 1024
        return found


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
    made = f'{digest(folder / "SHA256SUMS")} {key_id} {package.public_half(key).hex()} {notes}'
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
    if not waiting:
        check_space(facts, manifest)
    return facts, folder, manifest, name, waiting


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('action', choices=('status', 'check'))
    p.add_argument('host', help='the player: a name or address, root@ is added')
    p.add_argument('folder', type=Path, nargs='?', help='the finished image, what build.py --package made')
    p.add_argument('--key', type=Path, help='the private signing key (0600, outside every repository)')
    p.add_argument('--key-id', help="its name in the player's trust file")
    p.add_argument('--identity', type=Path, help='SSH key for the player')
    p.add_argument('--known-hosts', type=Path, help="file with the player's host key")
    p.add_argument('--port', type=int)
    p.add_argument('--work', type=Path, help='folder for the signed package (default: FOLDER-update)')
    p.add_argument('--notes', default='', help='what is new, for the Software Update page')
    a = p.parse_args(argv)
    if a.action != 'status' and not (a.folder and a.key and a.key_id):
        p.error(f'{a.action} needs FOLDER, --key and --key-id')
    options = [*(('-i', str(a.identity)) if a.identity else ()), *(('-p', str(a.port)) if a.port else ()),
               *((f'-oUserKnownHostsFile={a.known_hosts}',) if a.known_hosts else ())]
    player = Player(a.host, options)
    try:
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
