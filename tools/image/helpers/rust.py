#!/usr/bin/env python3
"""The Rust toolchain from the official archives that tools/build/rust-toolchain.lock.json names.

rust.py fetch LOCK CACHE          on this machine: download what is missing, check every sha256
rust.py unpack LOCK FOLDER DEST   in the build: check again and unpack into DEST
"""
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tarfile
import tempfile
import urllib.request


def archives(lock):
    """(file name, url, sha256) of each locked archive."""
    return [(item['url'].rsplit('/', 1)[-1], item['url'], item['sha256'])
            for item in lock['packages']]


def check(path, sha256):
    with path.open('rb') as stream:
        found = hashlib.file_digest(stream, 'sha256').hexdigest()
    if found != sha256:
        raise SystemExit(f'{path}: sha256 is {found}, the lock says {sha256}')


def fetch(lock, cache):
    """Every locked archive in cache; one that is there with other bytes is not replaced."""
    cache = Path(cache)
    cache.mkdir(parents=True, exist_ok=True)
    for name, url, sha256 in archives(lock):
        target = cache / name
        if target.exists():
            check(target, sha256)
            continue
        partial = cache / (name + '.partial')
        print(f'Fetching {name}', flush=True)
        try:
            with urllib.request.urlopen(url, timeout=120) as source, partial.open('wb') as out:
                shutil.copyfileobj(source, out)
            check(partial, sha256)
            partial.replace(target)
        finally:
            partial.unlink(missing_ok=True)


def unpack(lock, folder, dest):
    """Check every archive, then copy what its components' manifests name, as install.sh does."""
    folder, dest = Path(folder), Path(dest)
    for name, _, sha256 in archives(lock):
        check(folder / name, sha256)
    for name, _, _ in archives(lock):
        with tempfile.TemporaryDirectory() as temp:
            with tarfile.open(folder / name) as stream:
                stream.extractall(temp, filter='data')
            top = Path(temp) / name.removesuffix('.tar.xz')
            for component in (top / 'components').read_text().split():
                install(top / component, dest)


def install(component, dest):
    for line in (component / 'manifest.in').read_text().splitlines():
        kind, _, name = line.partition(':')
        source, target = component / name, dest / name
        target.parent.mkdir(parents=True, exist_ok=True)
        if kind == 'file':
            shutil.copy2(source, target)
        elif kind == 'dir':
            shutil.copytree(source, target, symlinks=True, dirs_exist_ok=True)
        else:
            raise SystemExit(f'{component.name}: unknown manifest line {line!r}')


if __name__ == '__main__':
    command, lock, *folders = sys.argv[1:]
    {'fetch': fetch, 'unpack': unpack}[command](json.loads(Path(lock).read_text()), *folders)
