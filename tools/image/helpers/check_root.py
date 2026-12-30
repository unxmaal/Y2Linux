#!/usr/bin/env python3
"""check_root.py ROOTFS.TAR public|private PROJECT: what the finished root may and may not hold.

No MediaTek radio file (the names validate.py takes from tools/connectivity/provision.py, and the
ones contexts.py refuses), only the link to the owner's copy on Y2DATA. The public variant holds
nothing of libfreeaptx, no Last.fm or report-upload key, no app launcher, no app and no music sync;
the private one must hold libfreeaptx. The root says itself which of the two it is.
No root may offer updates before it trusts a release key of the fork, and each source needs its key.
A root that passes is printed as a list: what was looked for, then every entry. A refusal names
paths, never a value.
"""
import fnmatch
import json
from pathlib import Path
import re
import stat
import sys
import tarfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import key_files  # noqa: E402

# As contexts.REFUSED names the radio firmware.
PATTERNS = ('WIFI_RAM_CODE*', 'WMT_SOC.cfg', 'mt6572_82_patch*', 'modem_*.img', 'mt6627_fm_*.bin')
LINK = ('lib/firmware/mediatek/mt6582', '/data/firmware/mt6582')


CAPABILITIES, CHANNEL, TRUST = (f'etc/y2linux/{name}.json' for name in
                                ('capabilities', 'update-channel', 'update-trust'))
# The fork's keys; upstream's are called platform-v1-...
FORK_KEY = 'unxmaal-'

VERSIONS = 'etc/y2linux/versions.json'
KEY_FILES = tuple(target for _, target, _, _ in key_files.FILES)


def key_forms():
    """For each key file, the patterns of its fields with values of the right form."""
    forms = []
    for _, target, names, _ in key_files.FILES:
        template = key_files.TEMPLATES / (target.rsplit('/', 1)[-1] + '.in')
        forms.append([re.compile(rf'"{re.escape(field)}"\s*:\s*"{names[value[2:-1]][0]}"'.encode())
                      for field, value in json.loads(template.read_text()).items()])
    return forms


def keys(stream, members):
    """Key files by their path, and anything else that holds what one of them would."""
    forms, found = key_forms(), []
    for name, member in sorted(members.items()):
        if name in KEY_FILES:
            found.append(f'key file in the public variant: {name}')
        elif member.isreg():
            data = stream.extractfile(member).read()
            if any(all(field.search(data) for field in form) for form in forms):
                found.append(f'key in the public variant: {name}')
    return found


def said(stream, members):
    """What the root says about itself: its edition and what it carries, each None if it does not."""
    try:
        versions = json.loads(stream.extractfile(members[VERSIONS]).read())
        return versions.get('edition'), versions.get('carries')
    except (KeyError, TypeError, AttributeError, ValueError):
        return None, None


def updates(stream, members):
    """An offer of updates in a root that does not trust the fork's own releases."""
    read, found = {}, []
    for name in (CAPABILITIES, CHANNEL, TRUST):
        try:
            read[name] = json.loads(stream.extractfile(members[name]).read())
            if name == CAPABILITIES:
                enabled = read[name]['capabilities']['ota']['enabled']
            elif name == CHANNEL:
                places = [read[name].get(f) for f in ('manifest_url', 'index_url', 'release_url', 'sources')]
            else:
                ours = any(key['id'].startswith(FORK_KEY) and key['purpose'] == 'release'
                           and key['status'] == 'active' for key in read[name]['keys'])
                active = {key['id'] for key in read[name]['keys'] if key['status'] == 'active'}
        except (KeyError, TypeError, AttributeError, ValueError):
            found.append(f'{name} cannot be read, so it is not known whether the image offers updates')
    if found:
        return found
    if ours:
        return [f'{CHANNEL}: the source {source.get("id")} names no active key of {TRUST}'
                for source in places[-1] or [] if source.get('key_id') not in active] + [
                    f'{CHANNEL}: the source {source.get("id")} does not say that it always has an index'
                    for source in places[-1] or [] if str(source.get('key_id')).startswith(FORK_KEY)
                    and not (source.get('needs_index') is True and source.get('index_url') and source.get('release_url'))]
    if enabled is not False:
        found.append(f'{CAPABILITIES}: ota is enabled')
    if any(places):
        found.append(f'{CHANNEL}: it names a place for updates')
    return [f'{line}, but {TRUST} holds no active release key of the fork' for line in found]


def provisioned(project):
    """The names of the owner's firmware files and defaults."""
    sys.path.insert(0, str(project))
    from tools.connectivity.provision import DEFAULTS, INVENTORY
    return set(DEFAULTS) | {x['filename'] for x in json.loads(INVENTORY.read_text())['files']}


def failures(rootfs, variant, names):
    """What is wrong with the root in the tar, one line each."""
    if variant not in ('public', 'private'):
        raise ValueError(f'unknown variant {variant!r}')
    from tools.update import parts  # in the image build only main() knows where the project is
    with tarfile.open(rootfs) as stream:
        members = {m.name.removeprefix('./'): m for m in stream}
        carried = parts.search(parts.tar(stream))
        found = keys(stream, members) if variant == 'public' else []
        if variant == 'public':
            found += [f'app launcher or app in the public variant: {name}' for name in carried['launcher']]
            found += [f'music sync in the public variant: {name}' for name in carried['sync']]
        edition, carries = said(stream, members)
        if edition != variant:
            found.append(f'{VERSIONS} does not say that this is the {variant} edition')
        try:
            right = parts.carried(carried)
        except ValueError as error:
            found.append(str(error))
        else:
            if carries != right:
                found.append(f'{VERSIONS} does not say that this root carries {right}')
        found += updates(stream, members)
    for name in sorted(members):
        base = name.rsplit('/', 1)[-1]
        if base in names or any(fnmatch.fnmatch(base, p) for p in PATTERNS):
            found.append(f'MediaTek radio file in the root: {name}')
    link = members.get(LINK[0])
    if link is None or not link.issym() or link.linkname != LINK[1]:
        found.append(f'{LINK[0]} is not the link to {LINK[1]}')
    aptx = carried['aptx']
    if variant == 'public' and aptx:
        found += [f'libfreeaptx in the public variant: {name}' for name in aptx]
    elif variant == 'private' and not any(fnmatch.fnmatch(n, parts.PARTS['aptx']) for n in aptx):
        found.append('the private variant has no usr/lib/libfreeaptx.so*')
    return found


def contents(rootfs, variant, names):
    """The list of a root that failures() has nothing against."""
    lines = [f'root ({variant})', f'no MediaTek radio file ({len(names)} names and {", ".join(PATTERNS)})']
    if variant == 'public':
        lines += [f'no Last.fm or report-upload key ({", ".join(KEY_FILES)}, or their form in any file)',
                  'no libfreeaptx', 'no app launcher and no app', 'no music sync']
    lines.append('')
    with tarfile.open(rootfs) as stream:
        for member in sorted(stream, key=lambda m: m.name.removeprefix('./')):
            kind = ('l' if member.issym() else 'h' if member.islnk() else 'd' if member.isdir() else
                    '-' if member.isreg() else 'c' if member.ischr() else 'b' if member.isblk() else 'p')
            link = f' -> {member.linkname}' if member.linkname else ''
            lines.append(f'{kind} {stat.S_IMODE(member.mode):04o} {member.size:10} '
                         f'{member.name.removeprefix("./")}{link}')
    return '\n'.join(lines) + '\n'


def main(rootfs, variant, project):
    names = provisioned(Path(project))
    found = failures(rootfs, variant, names)
    if found:
        raise SystemExit('root rejected:\n- ' + '\n- '.join(found))
    print(contents(rootfs, variant, names), end='')


if __name__ == '__main__':
    main(*sys.argv[1:])
