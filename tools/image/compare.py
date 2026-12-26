#!/usr/bin/env python3
"""compare.py OLD NEW: name every difference between two builds, and exit 1 if there is one.

OLD and NEW are two root archives (.tar), two files, or two folders of build output. A root archive
is compared entry by entry, everything else by its bytes. No content is ever printed.
"""
import argparse
import hashlib
from pathlib import Path
import sys
import tarfile

XATTR = 'SCHILY.xattr.'


def digest(stream):
    return hashlib.file_digest(stream, 'sha256').hexdigest()


def root_entries(path):
    """What an image keeps of each entry, by name."""
    entries = {}
    with tarfile.open(path) as archive:
        for member in archive:
            name = member.name.removeprefix('./')
            if name in entries:
                raise ValueError(f'{path} holds {name} twice')
            entries[name] = {
                'type': member.type, 'mode': member.mode, 'uid': member.uid, 'gid': member.gid,
                'link': member.linkname, 'device': (member.devmajor, member.devminor),
                'mtime': member.mtime,
                'xattrs': {k: v for k, v in member.pax_headers.items() if k.startswith(XATTR)},
                'sha256': digest(archive.extractfile(member)) if member.isreg() else None}
    return entries


def file_entry(path):
    if path.is_symlink():
        return {'link': str(path.readlink()), 'sha256': None}
    with path.open('rb') as stream:
        return {'link': None, 'sha256': digest(stream)}


def differences(old, new):
    """(lines, names in both with the fields that differ)."""
    lines = [f'GONE {name}' for name in sorted(old.keys() - new.keys())]
    lines += [f'ADDED {name}' for name in sorted(new.keys() - old.keys())]
    changed = {}
    for name in sorted(old.keys() & new.keys()):
        fields = [field for field in old[name] if old[name][field] != new[name][field]]
        if fields:
            changed[name] = fields
    return lines, changed


def compare_roots(old, new):
    before, after = root_entries(old), root_entries(new)
    lines, changed = differences(before, after)
    lines += [f'DIFF {name}: {", ".join(fields)}' for name, fields in changed.items()]
    if not lines and file_entry(old) != file_entry(new):
        lines = [f'DIFF {old.name}: sha256, but every entry is the same']
    return lines, f'{len(before)} root entries'


def compare_folders(old, new):
    before, after = ({str(path.relative_to(folder)): file_entry(path)
                      for path in folder.rglob('*') if path.is_symlink() or not path.is_dir()}
                     for folder in (old, new))
    if not before and not after:
        raise ValueError('both folders are empty')
    lines, changed = differences(before, after)
    for name, fields in changed.items():
        if name.endswith('.tar') and fields == ['sha256']:
            inside, _ = compare_roots(old / name, new / name)
            lines += [f'DIFF {name}: {line.removeprefix("DIFF ")}' for line in inside]
        else:
            lines.append(f'DIFF {name}: {", ".join(fields)}')
    return lines, f'{len(before)} files'


def compare(old, new):
    if old.is_dir() and new.is_dir():
        return compare_folders(old, new)
    if not (old.is_file() and new.is_file()):
        raise ValueError(f'{old} and {new} are not two files or two folders')
    if old.suffix == new.suffix == '.tar':
        return compare_roots(old, new)
    return ([] if file_entry(old) == file_entry(new) else [f'DIFF {old.name}: sha256']), '1 file'


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('old', type=Path)
    parser.add_argument('new', type=Path)
    args = parser.parse_args(argv)
    try:
        lines, count = compare(args.old, args.new)
    except (ValueError, OSError, tarfile.TarError) as error:
        parser.error(str(error))
    print('\n'.join(lines) or f'same: {count}')
    return bool(lines)


if __name__ == '__main__':
    sys.exit(main())
