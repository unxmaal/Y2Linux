"""The source notice of a package: where the source of this very build is, and whose work it is based on."""
# SPDX-License-Identifier: GPL-2.0-only
from pathlib import Path
import re
import subprocess

UPSTREAM = 'https://github.com/SchulzCode/'
OWN = ('# Source and copyright\n\nCanonical source: {linux} at manifest build_git_commit.{credit} Locked Linux6.18 and Buildroot inputs '
       'are recorded alongside this notice. Existing upstream/donor copyright and GPL notices remain in their source files; no source '
       'attribution has been removed. This is an owner-local manual test package, not a public distribution/legal qualification. '
       'Third-party package sources and full license collection must accompany a later public release. No device calibration or private '
       'key is included.\n')
PUBLIC = ('# Source and copyright\n\nPublic Y2Linux release package. Corresponding source: {linux} and {reborn} at the baseline tag of this '
       'release (manifest build_git_commit and reborn_source_commit), and the Buildroot legal-info archive (licence texts, manifests and '
       'the sources of this project\'s own packages) with the third-party source archive (package sources and patches), attached to or '
       'linked from the same GitHub release.{credit} The kernel is Linux at the pinned tools/build/inputs.lock.json archive with the '
       'overlays in kernel/patches/. No MediaTek radio firmware, device calibration, SSH key or private key is included. Bluetooth '
       'codecs: SBC, AAC (fdk-aac-free) and LDAC.\n')


def address(repository):
    """The GitHub page of a checkout's origin, without a login in it; None for any other origin."""
    result = subprocess.run(['git', 'remote', 'get-url', 'origin'], cwd=repository, capture_output=True, text=True)
    found = re.fullmatch(r'(?:https://(?:[^/@]+@)?github\.com/|(?:ssh://)?git@github\.com[:/])([\w.-]+/[\w.-]+?)(?:\.git)?/?', result.stdout.strip())
    return 'https://github.com/' + found[1] if found else None


def notice(text, linux, reborn, public):
    """`text` with the addresses of the checkouts this package was built from."""
    pages = {'Y2Linux': address(linux), 'Y2Reborn': address(reborn) if Path(reborn).is_dir() else None}
    if public and None in pages.values():
        raise ValueError('a public package names its source: origin of Y2Linux and Y2Reborn must be on GitHub')
    changed = [name for name, page in pages.items() if page != UPSTREAM + name and (page or name == 'Y2Linux')]
    credit = ' This is a changed version of ' + ' and '.join(UPSTREAM + name for name in changed) + '.' if changed else ''
    return text.format(linux=pages['Y2Linux'] or 'the Y2Linux checkout of the builder', reborn=pages['Y2Reborn'], credit=credit)
