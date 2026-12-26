"""Stub."""
import subprocess

from tools.image import contexts


def arguments(linux, linux_commit, reborn, reborn_commit):
    return dict.fromkeys(('GIT_COMMIT', 'GIT_TIME', 'GIT_DESCRIBE'), '')


def command(folder, target, args, named, out):
    return ['docker', 'build']


def main(argv=None):
    contexts.make()
