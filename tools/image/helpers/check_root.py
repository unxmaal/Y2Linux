#!/usr/bin/env python3
"""check_root.py ROOTFS.TAR public|private PROJECT: what the finished root may and may not hold.

No MediaTek radio file (the names validate.py takes from tools/connectivity/provision.py, and the
ones contexts.py refuses), only the link to the owner's copy on Y2DATA. The public variant holds
nothing of libfreeaptx; the private one must hold it.
"""
import fnmatch
import json
from pathlib import Path
import sys
import tarfile

# As contexts.REFUSED names the radio firmware.
PATTERNS = ('WIFI_RAM_CODE*', 'WMT_SOC.cfg', 'mt6572_82_patch*', 'modem_*.img', 'mt6627_fm_*.bin')
LINK = ('lib/firmware/mediatek/mt6582', '/data/firmware/mt6582')


def provisioned(project):
    """The names of the owner's firmware files and defaults."""
    sys.path.insert(0, str(project))
    from tools.connectivity.provision import DEFAULTS, INVENTORY
    return set(DEFAULTS) | {x['filename'] for x in json.loads(INVENTORY.read_text())['files']}


def failures(rootfs, variant, names):
    """What is wrong with the root in the tar, one line each."""
    if variant not in ('public', 'private'):
        raise ValueError(f'unknown variant {variant!r}')
    with tarfile.open(rootfs) as stream:
        members = {m.name.removeprefix('./'): m for m in stream}
    found = []
    for name in sorted(members):
        base = name.rsplit('/', 1)[-1]
        if base in names or any(fnmatch.fnmatch(base, p) for p in PATTERNS):
            found.append(f'MediaTek radio file in the root: {name}')
    link = members.get(LINK[0])
    if link is None or not link.issym() or link.linkname != LINK[1]:
        found.append(f'{LINK[0]} is not the link to {LINK[1]}')
    aptx = sorted(n for n in members if 'freeaptx' in n.rsplit('/', 1)[-1])
    if variant == 'public' and aptx:
        found += [f'libfreeaptx in the public variant: {name}' for name in aptx]
    elif variant == 'private' and not any(fnmatch.fnmatch(n, 'usr/lib/libfreeaptx.so*')
                                          for n in aptx):
        found.append('the private variant has no usr/lib/libfreeaptx.so*')
    return found


def main(rootfs, variant, project):
    names = provisioned(Path(project))
    found = failures(rootfs, variant, names)
    if found:
        raise SystemExit('root rejected:\n- ' + '\n- '.join(found))
    print(f'root ({variant}): none of {len(names)} radio files, libfreeaptx as it must be')


if __name__ == '__main__':
    main(*sys.argv[1:])
