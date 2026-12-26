#!/usr/bin/env python3
"""The locked userspace, unpacked again from the locked archives, to compare a folder with.

env.py unpack LOCKS DOWNLOADS APKS ROOT PACKAGES   check the archives; base system and packages
env.py compare ENV FRESH STAMP                     exit 1 and name the entries that differ

Compared: each entry's type, a file's mode and bytes, a folder's mode, a link's target. Not
compared: owners, times, xattrs, a folder's group and other write bits (the umask of whoever ran
tools/build/prepare.py), its marker and apk's log, which holds the time.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import sys

IGNORED = ('.y2-build-lock', 'var/log/apk.log')


def checked(path, sha256):
    with path.open('rb') as stream:
        found = hashlib.file_digest(stream, 'sha256').hexdigest()
    if found != sha256:
        raise SystemExit(f'{path}: sha256 is {found}, the lock says {sha256}')
    return path


def unpack(locks, downloads, apks, root, packages):
    """As tools/build/prepare.py starts: the base system, then the packages of both locks."""
    from tools.build.prepare import extract
    base = json.loads((locks / 'inputs.lock.json').read_text())
    extra = json.loads((locks / 'connectivity-host.lock.json').read_text())
    system = next(item for item in base['base_archives'] if item['destination'] == 'rootfs')
    archive = checked(downloads / system['name'], system['sha256'])
    groups = [(group, [checked(apks / item['name'], item['sha256'])
                       for item in lock['apk_packages']])
              for group, lock in (('base', base), ('extra', extra))]
    root.mkdir()
    extract(archive, root)
    # packages: prepare.py mounts the archives there, and bwrap leaves the folder.
    for name in ('project', 'src', 'build', 'packages'):
        (root / name).mkdir(exist_ok=True)
    for group, found in groups:
        (packages / group).mkdir(parents=True)
        for path in found:
            shutil.copy(path, packages / group)


def entries(root):
    found = {}
    def fail(error):
        raise error
    for folder, folders, files in os.walk(root, onerror=fail):
        for name in folders + files:
            path = Path(folder) / name
            info = path.lstat()
            if stat.S_ISLNK(info.st_mode):
                entry = ('link', os.readlink(path))
            elif stat.S_ISDIR(info.st_mode):
                entry = ('folder', oct(stat.S_IMODE(info.st_mode) & ~0o022))
            elif stat.S_ISREG(info.st_mode):
                with path.open('rb') as stream:
                    digest = hashlib.file_digest(stream, 'sha256').hexdigest()
                entry = ('file', oct(stat.S_IMODE(info.st_mode)), digest)
            else:
                entry = ('special', oct(info.st_mode))
            found[str(path.relative_to(root))] = entry
    for name in IGNORED:
        found.pop(name, None)
    return found


def differences(env, fresh):
    have, want = entries(env), entries(fresh)
    return [f'{name}: {have.get(name, "missing")}, locked: {want.get(name, "no such entry")}'
            for name in sorted(have.keys() | want.keys()) if have.get(name) != want.get(name)]


def compare(env, fresh, stamp):
    found = differences(env, fresh)
    if found:
        print('\n'.join(found[:40]))
        raise SystemExit(f'{len(found)} entries of the environment folder differ from the locked '
                         'archives')
    stamp.write_text(f'{len(entries(env))} entries as the locked archives give them\n')


if __name__ == '__main__':
    command, *paths = sys.argv[1:]
    {'unpack': unpack, 'compare': compare}[command](*map(Path, paths))
