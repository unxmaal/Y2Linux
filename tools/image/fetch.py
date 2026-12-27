#!/usr/bin/env python3
"""Fill this checkout's .cache with what tools/image/build.py reads: the locked environment and archives
(tools/build/prepare.py), and in buildroot-dl the archive of every package of the image.

Buildroot downloads and checks them itself, with the changes to its packages that the build makes too.
Nothing is compiled. What is there already is kept. Y2Reborn must be beside this checkout.
"""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

PROJECT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(PROJECT))
from tools.production.ffmpeg9 import apply as ffmpeg9  # noqa: E402
from tools.production.modernize_buildroot import apply as modernize  # noqa: E402
from tools.production.prepare import buildroot_source  # noqa: E402


def fetch(project):
    subprocess.run(['python3', 'tools/build/prepare.py'], cwd=project, check=True)
    source, _ = buildroot_source(project)
    packages = project / '.cache/buildroot-dl'
    modernize(source)
    ffmpeg9(source, packages)
    # Buildroot needs a configured output folder to know the packages. It unpacks nothing there.
    with tempfile.TemporaryDirectory(prefix='fetch-', dir=project / '.cache') as folder:
        for target in ('y2_production_defconfig', 'source'):
            subprocess.run(['make', '-C', source, f'O={folder}', f'BR2_EXTERNAL={project / "buildroot"}',
                            f'BR2_DL_DIR={packages}', target], env=dict(os.environ, Y2_ARTIFACT_DIR=folder),
                           check=True)


if __name__ == '__main__':
    argparse.ArgumentParser(description=__doc__).parse_args()
    fetch(PROJECT)
