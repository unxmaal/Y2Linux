#!/usr/bin/env python3
"""Package a build: the package stage's image, run without a network, with the root's images of the
output folder and the stock firmware folder bound read-only. BuildKit never sees the stock firmware.
build.py --package calls this."""
from pathlib import Path


def command(image, images, stock, export, public_key, public, name=None, pages=None):
    """The docker command that packages. images: the output folder's buildroot/images, which the
    container checks against the sums in its own image; export must be empty; a private package
    needs a key.
    The container reads the owner's keys from stdin (helpers/keyroot.py): nothing about them is
    in its specification, which Docker keeps on disk even after the container is removed.
    --init: as process 1 the shell would ignore the signal that stops a run.
    pages: the GitHub page of each checkout or None; the container has no checkout to ask."""
    images, stock, export = (Path(path).resolve() for path in (images, stock, export))
    if export.exists() and any(export.iterdir()):
        raise SystemExit(f'{export}: not empty')
    check_key(public_key, public)
    # stock keeps its path: the private manifest records where the restore files are.
    mounts = [f'{images}:/root-images:ro', f'{stock}:{stock}:ro', f'{export}:/export']
    options = ['--public'] if public else ['--public-key', '/owner.pub']
    if not public:
        mounts.append(f'{Path(public_key).resolve()}:/owner.pub:ro')
    line = ['docker', '--context', 'rootless', 'run', '--rm', '--network=none', '--user', '0:0',
            '--init', '--interactive', '--log-driver', 'none']
    if name:
        line += ['--name', name]
    for repository, page in (pages or {}).items():
        if page:
            line += ['--env', f'{repository.upper().replace("Y2", "Y2_")}_PAGE={page}']
    for mount in mounts:
        line += ['--volume', mount]
    return line + [image, 'sh', '/usr/local/lib/package.sh', *options, '--stock', str(stock)]


def check_key(public_key, public):
    if public:
        return
    key = public_key and Path(public_key)
    if not key or key.suffix != '.pub' or key.is_symlink() or not key.is_file():
        raise SystemExit('a private package needs --public-key, an existing .pub file')
