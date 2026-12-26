"""Fetch the image's fallback fonts for Y2Reborn's tests, at the versions and hashes of buildroot/package/y2-font-*.

    tools/development/test-fonts.py DIRECTORY    # prints NAME=path lines for the environment
"""
# SPDX-License-Identifier: GPL-2.0-only
from pathlib import Path
from urllib.parse import unquote
from urllib.request import urlopen
import hashlib
import re
import sys

PACKAGES = Path(__file__).resolve().parents[2]/'buildroot/package'
FONTS = {'cjk': 'REBORN_CJK_FONT', 'emoji': 'REBORN_EMOJI_FONT', 'symbols': 'REBORN_SYMBOLS_FONT',
         'symbols2': 'REBORN_SYMBOLS2_FONT'}


def source(font):
    """The font's address and SHA-256, as its package names them."""
    name = f'y2-font-noto-{font}'
    values = dict(re.findall(r'^Y2_FONT_NOTO_[A-Z0-9]+_([A-Z]+) = (\S+)$', (PACKAGES/name/f'{name}.mk').read_text(), re.M))
    site = re.sub(r'\$\(Y2_FONT_NOTO_[A-Z0-9]+_VERSION\)', values['VERSION'], values['SITE'])
    hashes = {file: digest for digest, file in re.findall(r'^sha256\s+(\S+)\s+(\S+)$', (PACKAGES/name/f'{name}.hash').read_text(), re.M)}
    return f"{site}/{values['SOURCE']}", hashes[values['SOURCE']]


def main(directory):
    directory = Path(directory).resolve()
    directory.mkdir(parents=True, exist_ok=True)
    for font, variable in FONTS.items():
        address, digest = source(font)
        path = directory/unquote(address.rsplit('/', 1)[1])
        if not path.is_file():
            with urlopen(address, timeout=120) as answer:
                data = answer.read()
            path.write_bytes(data)
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            path.unlink()
            sys.exit(f'{font}: not the font of the image: {address}')
        print(f'{variable}={path}')


if __name__ == '__main__':
    main(sys.argv[1])
