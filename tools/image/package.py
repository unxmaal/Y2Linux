#!/usr/bin/env python3
"""Package a build: the package stage's image, run without a network, with the stock firmware
folder bound read-only. BuildKit never sees the stock firmware. build.py --package calls this."""
from pathlib import Path


def command(image, stock, export, public_key, public, name=None, env=()):
    """The docker command that packages; export must be empty, a private package needs a key.
    env names variables the container takes from the docker client's environment."""
    stock, export = Path(stock).resolve(), Path(export).resolve()
    if export.exists() and any(export.iterdir()):
        raise SystemExit(f'{export}: not empty')
    check_key(public_key, public)
    # stock keeps its path: the private manifest records where the restore files are.
    mounts = [f'{stock}:{stock}:ro', f'{export}:/export']
    options = ['--public'] if public else ['--public-key', '/owner.pub']
    if not public:
        mounts.append(f'{Path(public_key).resolve()}:/owner.pub:ro')
    line = ['docker', '--context', 'rootless', 'run', '--rm', '--network=none', '--user', '0:0']
    if name:
        line += ['--name', name]
    for variable in env:
        # The name only: the value is on no command line.
        line += ['--env', variable]
    for mount in mounts:
        line += ['--volume', mount]
    return line + [image, 'sh', '/usr/local/lib/package.sh', *options, '--stock', str(stock)]


def check_key(public_key, public):
    if public:
        return
    key = public_key and Path(public_key)
    if not key or key.suffix != '.pub' or key.is_symlink() or not key.is_file():
        raise SystemExit('a private package needs --public-key, an existing .pub file')
