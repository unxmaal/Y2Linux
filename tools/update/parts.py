#!/usr/bin/env python3
"""parts.py ROOT VERSIONS.JSON: name in both versions.json what only a private image carries.

One search for a root as a folder, a tar or an ext4 image: the build writes its answer into
versions.json, package.py signs it, check_root.py refuses all it finds in a public root."""
# SPDX-License-Identifier: GPL-2.0-only
import fnmatch
import json
import os
from pathlib import Path
import re
import stat
import struct
import sys

VERSIONS = 'etc/y2linux/versions.json'
# Each part and the file without which it does not work; the platform's staging.rs has the same.
PARTS = {'launcher': 'usr/sbin/mogrix-appd', 'aptx': 'usr/lib/libfreeaptx.so*',
         'lastfm': 'usr/share/*/lastfm-api.json', 'reports': 'usr/share/y2linux/report-upload.json',
         'sync': 'usr/bin/ponticello-pull'}
# The launcher works only with a player that knows its socket.
PLAYER, SOCKET = 'usr/bin/reborn', b'/run/mogrix/appd.sock'
# What only the launcher, a player built with it and its apps hold. The platform names the service
# mogrix-appd in its reset plan and supervisor: that is no launcher.
LAUNCHER = re.compile(rb'MOGRIX_[A-Z]|mogrix-app(?!d)|/(?:run|usr/share)/mogrix|^mogrix:', re.MULTILINE)


def search(files):
    """{part: every path that belongs to it} from (path, function that reads it or None) pairs, and under
    `player` the player if it knows the launcher."""
    found = {part: [] for part in (*PARTS, 'player')}
    for name, read in files:
        body = read() if read else b''
        if 'mogrix' in name.lower() or LAUNCHER.search(body):
            found['launcher'].append(name)
        if name == PLAYER and SOCKET in body:
            found['player'].append(name)
        if 'ponticello' in name:
            found['sync'].append(name)
        if 'freeaptx' in name.rsplit('/', 1)[-1]:
            found['aptx'].append(name)
        for part in ('lastfm', 'reports'):
            if fnmatch.fnmatchcase(name, PARTS[part]):
                found[part].append(name)
    return {part: sorted(names) for part, names in found.items()}


def carried(found):
    """The parts that work: traces alone (the launcher's code in the player, say) are none."""
    there = [part for part, path in PARTS.items() if any(fnmatch.fnmatchcase(n, path) for n in found[part])]
    if ('launcher' in there) != bool(found['player']):
        raise ValueError('the root has the app launcher, but its player cannot open apps' if 'launcher' in there else
                         'the player opens apps, but the root is without the app launcher')
    return there


def tar(stream):
    for member in stream.getmembers():
        yield member.name.removeprefix('./'), member.isreg() and (
            lambda member=member: stream.extractfile(member).read()) or None


def folder(root):
    for at, folders, files in os.walk(root):
        for name in folders + files:
            path = Path(at, name)
            plain = path.is_file() and not path.is_symlink()
            yield path.relative_to(root).as_posix(), path.read_bytes if plain else None


def ext4(path):
    """Every file of an ext4 image, read without a tool: the sender's computer may have none."""
    with open(path, 'rb') as image:
        def at(offset, size):
            image.seek(offset)
            data = image.read(size)
            if len(data) != size:
                raise ValueError(f'{path}: the filesystem ends early')
            return data
        top = at(1024, 1024)
        if top[56:58] != b'\x53\xef':
            raise ValueError(f'{path}: not an ext4 image')
        first, log = struct.unpack_from('<2I', top, 20)
        block, per_group = 1024 << log, struct.unpack_from('<I', top, 40)[0]
        inode_size, features = struct.unpack_from('<H', top, 88)[0], struct.unpack_from('<I', top, 96)[0]
        wide = features & 0x80
        row = struct.unpack_from('<H', top, 254)[0] if wide else 32

        def inode(number):
            group, index = divmod(number - 1, per_group)
            entry = at((first + 1) * block + group * row, row)
            table = struct.unpack_from('<I', entry, 8)[0] | (struct.unpack_from('<I', entry, 40)[0] << 32 if wide else 0)
            return at(table * block + index * inode_size, inode_size)

        def extents(node):
            magic, count, _, depth = struct.unpack_from('<4H', node)
            if magic != 0xf30a:
                raise ValueError(f'{path}: a file without extents')
            for n in range(count):
                if depth:
                    low, high = struct.unpack_from('<IH', node, 12 + 12 * n + 4)
                    yield from extents(at((low | high << 32) * block, block))
                else:
                    logical, length, high, low = struct.unpack_from('<IHHI', node, 12 + 12 * n)
                    # Longer than 32768: set aside but never written, so it reads as zeros.
                    yield logical, length, None if length > 32768 else low | high << 32

        def content(entry):
            size = struct.unpack_from('<I', entry, 4)[0] | struct.unpack_from('<I', entry, 108)[0] << 32
            data = bytearray(size)
            for logical, length, start in extents(entry[40:100]):
                if start is not None:
                    part = at(start * block, min(length * block, size - logical * block))
                    data[logical * block:logical * block + len(part)] = part
            return bytes(data)

        def walk(number, prefix):
            data, offset = content(inode(number)), 0
            while offset < len(data):
                child, length, name_length = struct.unpack_from('<IHB', data, offset)
                if length < 8:
                    raise ValueError(f'{path}: a damaged folder')
                name = os.fsdecode(data[offset + 8:offset + 8 + name_length])
                offset += length
                if not child or name in ('.', '..'):
                    continue
                entry = inode(child)
                kind = stat.S_IFMT(struct.unpack_from('<H', entry)[0])
                yield prefix + name, (lambda entry=entry: content(entry)) if kind == stat.S_IFREG else None
                if kind == stat.S_IFDIR:
                    yield from walk(child, f'{prefix}{name}/')
        yield from walk(2, '')


def marked(versions, found):
    """versions.json with what the root carries."""
    return json.dumps({**versions, 'carries': carried(found)}, indent=2) + '\n'


def main(root, versions):
    text = marked(json.loads(Path(versions).read_text()), search(folder(root)))
    for path in (Path(root) / VERSIONS, Path(versions)):
        path.write_text(text)


if __name__ == '__main__':
    main(*sys.argv[1:])
