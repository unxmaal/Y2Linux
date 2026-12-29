"""Whether the download folder has every archive the image's Buildroot configuration needs.

The packages are built without a network, and the first archive that is missing used to stop the
build after an hour. Buildroot itself says what it needs: show-info lists the downloads of every
chosen package and where their sums are. What a package makes of its downloads and keeps beside
them (the Go modules of y2-tailscale) it names itself: a variable NAME with the path and NAME_SHA256
with the sum of the contents before compression.
"""
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import zlib

from tools.image.contexts import Refused

# The build's changes to Buildroot, by the scripts of the commit. FFmpeg's archive is only looked for here.
EDIT = '''
import sys
from pathlib import Path
from tools.production import ffmpeg9, modernize_buildroot
ffmpeg9.ensure_archive = lambda folder: None
modernize_buildroot.apply(Path(sys.argv[1]))
ffmpeg9.apply(Path(sys.argv[1]), Path(sys.argv[1]))
'''


def summed(stream, kind='sha256'):
    return hashlib.file_digest(stream, kind).hexdigest()


def run(line, folder=None, **env):
    try:
        return subprocess.run([str(part) for part in line], cwd=folder, check=True,
                              env=dict(os.environ, **env), capture_output=True, text=True).stdout
    except FileNotFoundError:
        raise Refused(f'{line[0]}: not found; it is needed to ask Buildroot for its archives') from None
    except subprocess.CalledProcessError as error:
        said = '\n'.join((error.stderr or error.stdout).splitlines()[-5:])
        raise Refused(f'Buildroot could not be asked for its archives:\n{said}') from None


def unpacked(project, reborn, downloads, work):
    """The locked Buildroot in work, with the changes the build makes."""
    lock = json.loads((project / 'buildroot/inputs.lock.json').read_text())
    archive = downloads / f'buildroot-{lock["version"]}.tar.xz'
    if not archive.is_file():
        raise Refused(f'{archive}: missing. tools/image/fetch.py fetches it')
    with archive.open('rb') as stream:
        if summed(stream) != lock['sha256']:
            raise Refused(f'{archive}: wrong sum. Delete it; tools/image/fetch.py fetches it')
    with tarfile.open(archive) as tar:
        tar.extractall(work, filter='fully_trusted')  # as tools/production/prepare.py
    source = work / f'buildroot-{lock["version"]}'
    # In the commit's folder: Python looks there first, not in the checkout this was started from.
    run([sys.executable, '-c', EDIT, source], project, Y2_REBORN_SOURCE=str(reborn),
        PYTHONDONTWRITEBYTECODE='1')
    return source


def asked(source, project, reborn, packages, out):
    """Buildroot's answers for the image's configuration: show-info, and the *_SHA256 variables with
    the variables they are the sums of."""
    # The contexts are no git repository: helpers/git answers for them, as in the build. The tree
    # names y2-platform's version, not an archive.
    path = f'{Path(__file__).resolve().parent / "helpers"}:{os.environ.get("PATH", os.defpath)}'

    def make(*targets):
        return run(['make', '-s', '--no-print-directory', '-C', source, f'O={out}',
                    f'BR2_EXTERNAL={project / "buildroot"}', f'BR2_DL_DIR={packages}', *targets],
                   Y2_ARTIFACT_DIR=str(out), Y2_REBORN_SOURCE=str(reborn), Y2_PLATFORM_TREE='0' * 12, PATH=path)
    make('y2_production_defconfig')
    info = make('show-info')
    sums = values(make('printvars', 'VARS=%_SHA256'))
    paths = [name.removesuffix('_SHA256') for name in sums]
    kept = values(make('printvars', f'VARS={" ".join(paths)}')) if paths else {}
    return json.loads(info[info.index('{'):info.rindex('}') + 1]), {**sums, **kept}


def values(text):
    return dict(line.split('=', 1) for line in text.splitlines() if '=' in line)


def needed(info, variables, source, packages):
    """(path, kind, sum, packed) of every archive; no kind where Buildroot knows no sum."""
    found = {}
    for name, package in info.items():
        sums = {}
        for path in package.get('hashes', ()):
            for line in (source / path).read_text().splitlines():
                if len(part := line.split()) == 3 and part[0] in hashlib.algorithms_available:
                    sums[part[2]] = part[0], part[1]
        for download in package.get('downloads', ()):
            # Our own programs are built from the tree (the mirrors listed after it do not count).
            if download['uris'][0].startswith('local+'):
                continue
            path = packages / package['dl_dir'] / download['source']
            found[path] = (path, *sums.get(download['source'], (None, None)), False)
        prefix = name.upper().replace('-', '_') + '_'
        for variable, value in variables.items():
            path = Path(variables.get(variable.removesuffix('_SHA256'), ''))
            if variable.startswith(prefix) and variable.endswith('_SHA256') and path.is_relative_to(packages):
                found[path] = path, 'sha256', value, True
    return sorted(found.values())


def fault(path, kind, wanted, packed):
    if not path.is_file():
        return 'missing'
    if kind:
        try:
            with (gzip.open if packed else open)(path, 'rb') as stream:
                right = summed(stream, kind) == wanted
        except (OSError, EOFError, zlib.error):
            right = False
        if not right:
            return 'wrong sum'
    return None


def check(project, reborn, downloads, packages, work):
    """Refuse a download folder without an archive the commit's configuration needs."""
    with tempfile.TemporaryDirectory(prefix='archives-', dir=work) as folder:
        source = unpacked(project, reborn, downloads, Path(folder))
        archives = needed(*asked(source, project, reborn, packages, Path(folder) / 'out'), source, packages)
    if not archives:
        raise Refused('Buildroot names no archive for this configuration: that cannot be right')
    faults = [f'  {path.relative_to(packages)}: {what}' for path, *rest in archives
              if (what := fault(path, *rest))]
    if faults:
        raise Refused('\n'.join([f'{len(faults)} of {len(archives)} archives are not right in {packages}:',
                                 *faults, 'python3 tools/image/fetch.py fetches them, run in the checkout '
                                 'that has this .cache, at the commit to build. Delete those with a '
                                 'wrong sum first.']))
    print(f'archives: all {len(archives)} are there', flush=True)
