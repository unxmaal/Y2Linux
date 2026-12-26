"""Stub."""
import shutil
from pathlib import Path

PROJECT = (('kernel', 'x'), ('kernel/audio', 'x'))


class Refused(Exception):
    pass


def listed(path):
    return False


def fresh(dest):
    shutil.rmtree(dest)


def check_folder(folder):
    pass


def export(repo, commit, paths, dest):
    for name in paths:
        source = Path(repo) / name
        if source.is_dir():
            shutil.copytree(source, Path(dest) / name, symlinks=True)
        elif source.exists():
            Path(dest).mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, Path(dest) / name)


def make(*args, **kwargs):
    pass
