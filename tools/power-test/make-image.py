#!/usr/bin/env python3
"""The power test image: an install package whose system starts tools/power-test/run.sh and nothing else.

    make-image.py PACKAGE OUTPUT     # PACKAGE: the folder with Y2ROOT.img and SHA256SUMS; needs debugfs and e2fsck

Only Y2ROOT.img and the sums that name it change: the kernel is the package's, byte for byte."""
# SPDX-License-Identifier: GPL-2.0-only
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

RUN = Path(__file__).resolve().parent / 'run.sh'
TARGET = '/usr/libexec/y2-power-test'
STARTS = '::sysinit:/usr/libexec/reborn-boot-services'
STOPS = '::shutdown:/etc/init.d/rcK'


def sha256(path):
    with open(path, 'rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def inittab(text):
    """The start table with our program for the services, and nothing of theirs to stop."""
    for line in (STARTS, STOPS):
        if text.splitlines().count(line) != 1:
            raise SystemExit(f'/etc/inittab has no single line {line!r}')
    return text.replace(STARTS, f'::once:{TARGET}').replace(STOPS + '\n', '')


def debugfs(image, *commands):
    with tempfile.NamedTemporaryFile('w', suffix='.debugfs') as script:
        script.write('\n'.join(commands) + '\n')
        script.flush()
        result = subprocess.run(['debugfs', '-w', '-f', script.name, image], capture_output=True, text=True, check=True)
    said = [line for line in result.stderr.splitlines() if not line.startswith('debugfs ')]
    if said:
        raise SystemExit('debugfs: ' + '; '.join(said))


def read(image, path):
    return subprocess.run(['debugfs', '-R', f'cat {path}', image], capture_output=True, text=True, check=True).stdout


def write(image, path, source, mode):
    commands = [f'write {source} {path}', f'set_inode_field {path} mode 0100{mode}',
                f'set_inode_field {path} uid 0', f'set_inode_field {path} gid 0']
    debugfs(image, *commands)


def main(package, output):
    package, output = Path(package), Path(output)
    if output.exists():
        raise SystemExit(f'{output} exists')
    old = sha256(package / 'Y2ROOT.img')
    if old not in (package / 'SHA256SUMS').read_text():
        raise SystemExit('Y2ROOT.img is not the one SHA256SUMS names')
    shutil.copytree(package, output)
    image = output / 'Y2ROOT.img'
    with tempfile.TemporaryDirectory() as temporary:
        table = Path(temporary) / 'inittab'
        table.write_text(inittab(read(image, '/etc/inittab')))
        debugfs(image, 'rm /etc/inittab')
        write(image, '/etc/inittab', table, '644')
        write(image, TARGET, RUN, '755')
        if read(image, '/etc/inittab') != table.read_text() or read(image, TARGET) != RUN.read_text():
            raise SystemExit('the image does not hold what was written')
    subprocess.run(['e2fsck', '-fn', image], check=True, stdout=subprocess.DEVNULL)
    new = sha256(image)
    named = [path for path in sorted(output.rglob('*')) if path.suffix == '.json' and old in path.read_text()]
    before = {path.relative_to(output): sha256(path) for path in named}
    for path in named:
        path.write_text(path.read_text().replace(old, new))
    sums = (output / 'SHA256SUMS').read_text().replace(old, new)
    for path, was in before.items():
        sums = sums.replace(was, sha256(output / path))
    (output / 'SHA256SUMS').write_text(sums)
    print(f'{output}: Y2ROOT.img {new}')


if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
