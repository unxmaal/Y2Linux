#!/usr/bin/env python3
"""Build the image with BuildKit (docker context "rootless") from two commits.

The kernel is built first and alone, then everything else, so that no more than 6 jobs run.
Everything the build is given comes from the commits (contexts.py) or from host folders. The
commits lock the files of downloads and buildroot-dl by hash, and the Rust archives, which are
fetched here and checked again inside. The files of the locked environment are compared inside
with a fresh unpack of the locked archives (helpers/env.py says what is left out).
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import time
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.image import contexts, package  # noqa: E402
from tools.image.helpers import rust  # noqa: E402

HERE = Path(__file__).resolve().parents[2]
GIB = 1 << 30


def text(repo, *args):
    return contexts.git(repo, *args).decode().strip()


def resolved(repo, commit):
    return text(repo, 'rev-parse', '--verify', commit + '^{commit}')


def committed(repo, commit, path):
    return text(repo, 'show', f'{commit}:{path}')


def arguments(linux, linux_commit, reborn, reborn_commit):
    """The build arguments the two commits give; no stage asks git."""
    def read(path):
        return json.loads(committed(linux, linux_commit, path))
    kernel = read('tools/build/inputs.lock.json')
    userspace = read('buildroot/inputs.lock.json')
    release = read('tools/production/release.json')
    archive = next(entry for entry in kernel['base_archives']
                   if entry['name'].startswith('linux-'))
    commit = resolved(linux, linux_commit)
    # As tools/production/build.py names a build.
    build_id = release.get('build_id', 'Y2LINUX-REBORN-PREMIUM-'
                           + release['rootfs_version'].rsplit('.', 1)[-1].zfill(2))
    return {
        'LINUX_ARCHIVE': archive['name'], 'LINUX_SHA256': archive['sha256'],
        'KERNEL_EPOCH': str(kernel['source_date_epoch']),
        'BUILD_USER': kernel['build_user'], 'BUILD_HOST': kernel['build_host'],
        'BUILDROOT_VERSION': userspace['version'],
        'SOURCE_DATE_EPOCH': str(userspace['source_date_epoch']),
        'GIT_COMMIT': commit,
        'GIT_TIME': text(linux, 'show', '-s', '--format=%ct', commit),
        'GIT_DESCRIBE': text(linux, 'describe', commit),
        'PLATFORM_TREE': text(linux, 'rev-parse', '--short=12', commit + ':platform'),
        'BUILD_ID': build_id,
        'REBORN_COMMIT': resolved(reborn, reborn_commit),
    }


def host_folders(linux, linux_commit, reborn, reborn_commit, cache, rust_cache):
    """The named contexts that are host folders."""
    locks = b''.join(contexts.git(linux, 'show', f'{linux_commit}:tools/build/{name}')
                     for name in ('inputs.lock.json', 'connectivity-host.lock.json'))
    fingerprint = hashlib.sha256(locks).hexdigest()
    env = cache / ('environment-m5-' + fingerprint[:12])
    marker = env / '.y2-build-lock'
    if not marker.is_file() or marker.read_text().strip() != fingerprint:
        raise contexts.Refused(f'{env}: run tools/build/prepare.py, the environment is not '
                               'the one this commit locks')
    lock = json.loads(committed(linux, linux_commit, 'tools/build/rust-toolchain.lock.json'))
    channel = tomllib.loads(committed(reborn, reborn_commit, 'rust-toolchain.toml'))
    wanted = channel['toolchain']['channel']
    if wanted != lock['version']:
        raise contexts.Refused(f'Reborn asks for Rust {wanted}, the lock pins {lock["version"]}')
    dist = rust_cache / lock['version']
    rust.fetch(lock, dist)
    return {'downloads': cache / 'downloads', 'dl': cache / 'buildroot-dl', 'env': env,
            'apks': cache / 'apks', 'rust-dist': dist}


def key_arguments(lastfm, report, label):
    """The build argument and docker options for the owner's keys. The files are only looked at
    from outside (their mode); BuildKit reads them, and checks their content in the key stage."""
    given = [(name, Path(path).resolve()) for name, path in
             (('lastfm', lastfm), ('report', report)) if path]
    if bool(given) != bool(label):
        raise SystemExit('keys and --keys-label go together: the label, chosen by hand, is what '
                         'says that a key changed')
    flags = []
    for name, path in given:
        if not path.is_file():
            raise SystemExit(f'{path}: no such key file')
        if path.stat().st_mode & 0o077:
            raise SystemExit(f'{path} must be readable by its owner only (chmod 600)')
        flags += ['--secret', f'id={name},src={path}']
    return ({'KEYS_LABEL': label} if label else {}), flags


def command(folder, target, args, named, out, tag=None):
    """The docker command for one target of the contexts under folder."""
    line = ['docker', '--context', 'rootless', 'build', '--progress=plain',
            '-f', str(folder / 'image/Dockerfile'), '--target', target]
    for name, path in named.items():
        line += ['--build-context', f'{name}={path}']
    for name, value in args.items():
        line += ['--build-arg', f'{name}={value}']
    if tag:
        return line + ['--load', '--tag', tag]
    line += ['--output', f'type=local,dest={out}' if out else 'type=cacheonly']
    return line


def free(path):
    """Free bytes of the file system path is (or will be) on."""
    path = Path(path).resolve()
    while not path.exists():
        path = path.parent
    return shutil.disk_usage(path).free


def watch(line, disk, floor):
    """Run line; stop it (it alone) when the free space falls under floor."""
    process = subprocess.Popen(line)
    while process.poll() is None:
        if free(disk) < floor:
            process.terminate()
            process.wait()
            raise SystemExit(f'stopped: under {floor // GIB} GB free')
        time.sleep(5)
    if process.returncode:
        raise SystemExit(process.returncode)


def parser():
    p = argparse.ArgumentParser(description=__doc__,
                                epilog='Arguments after -- go to docker build.')
    p.add_argument('--linux', type=Path, required=True, help='Y2Linux repository')
    p.add_argument('--linux-commit', default='HEAD')
    p.add_argument('--reborn', type=Path, required=True, help='Y2Reborn repository')
    p.add_argument('--reborn-commit', default='HEAD')
    p.add_argument('--builder-commit', default='HEAD', help="commit of this checkout's "
                   'tools/image')
    p.add_argument('--contexts', type=Path, required=True, help='folder to make them in')
    p.add_argument('--reuse-contexts', action='store_true', help='build the folder as it is; '
                   'refused if it is of other commits')
    p.add_argument('--out', type=Path, required=True, help='new or empty folder')
    p.add_argument('--cache', type=Path, help="Y2Linux's .cache (default: in --linux)")
    p.add_argument('--rust-cache', type=Path, help='folder for the Rust archives (default: '
                   'rust-dist in --cache)')
    p.add_argument('--work', help='folder inside the build that holds both source trees')
    p.add_argument('--name', help='output folder name inside the build (Y2Linux/out/NAME)')
    p.add_argument('--target', help='build this one stage only')
    p.add_argument('--public', action='store_true', help='public codec set (no aptX); with '
                   '--package also the public package (no SSH key, no local paths)')
    p.add_argument('--lastfm-key', type=Path, help="Last.fm app key file, mode 600")
    p.add_argument('--report-key', type=Path, help='error report upload key file, mode 600')
    p.add_argument('--keys-label', help='chosen by hand; change it when a key changed')
    p.add_argument('--package', type=Path, help='also package into this new or empty folder')
    p.add_argument('--stock', type=Path, help='unpacked stock firmware folder, for --package')
    p.add_argument('--public-key', type=Path, help="owner's SSH public key, for --package")
    p.add_argument('--min-free-gb', type=float, default=12)
    p.add_argument('--stop-free-gb', type=float, default=8)
    return p


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    cut = argv.index('--') if '--' in argv else len(argv)
    a, extra = parser().parse_args(argv[:cut]), argv[cut + 1:]
    if free(a.contexts) < a.min_free_gb * GIB:
        raise SystemExit(f'under {a.min_free_gb:g} GB free at {a.contexts}: not started')
    if a.out.exists() and any(a.out.iterdir()):
        raise SystemExit(f'{a.out}: not empty; old files would stay beside the new ones')
    keys, secrets = key_arguments(a.lastfm_key, a.report_key, a.keys_label)
    if secrets and any(part.startswith('--cache-to') for part in extra):
        raise SystemExit('no cache export with keys: the key stage must stay on this machine')
    if a.package:
        if not a.stock or not a.stock.is_dir():
            raise SystemExit('--package needs --stock, the stock firmware folder')
        package.check_key(a.public_key, a.public)
        if a.package.exists() and any(a.package.iterdir()):
            raise SystemExit(f'{a.package}: not empty')
    # Each name is looked up once: a commit made while this runs must not name the build.
    linux, reborn, builder = (resolved(repo, commit) for repo, commit in (
        (a.linux, a.linux_commit), (a.reborn, a.reborn_commit), (HERE, a.builder_commit)))
    try:
        if a.reuse_contexts:
            contexts.check_stamp(a.contexts, linux, reborn, builder)
        else:
            contexts.make(a.linux, linux, a.reborn, reborn, HERE, builder, a.contexts)
        args = arguments(a.linux, linux, a.reborn, reborn)
        args.update({key: value for key, value in (('WORK', a.work), ('NAME', a.name))
                     if value})
        args['VARIANT'] = 'public' if a.public else 'private'
        args.update(keys)
        named = {'proj': a.contexts / 'proj', 'reborn': a.contexts / 'reborn'}
        cache = (a.cache or a.linux / '.cache').resolve()
        folders = host_folders(a.linux, linux, a.reborn, reborn, cache,
                               (a.rust_cache or cache / 'rust-dist').resolve())
        named.update(folders)
        for folder in folders.values():
            contexts.check_folder(folder)
    except contexts.Refused as error:
        raise SystemExit(f'refused: {error}') from None
    def docker(target, out=None, tag=None):
        line = command(a.contexts, target, args, named, out, tag) + secrets + extra
        line.append(str(a.contexts / 'image'))
        print(' '.join(line), flush=True)
        watch(line, a.contexts, a.stop_free_gb * GIB)

    for target in [a.target] if a.target else ['kernel-out', 'output']:
        docker(target, a.out if a.target or target == 'output' else None)
    if a.package:
        if not a.public:
            subprocess.run(['ssh-keygen', '-lf', str(a.public_key)], check=True)
        image = 'y2-package:' + args['GIT_COMMIT'][:12]
        docker('package', tag=image)
        a.package.mkdir(parents=True, exist_ok=True)
        try:
            watch(package.command(image, a.stock, a.package, a.public_key, a.public),
                  a.contexts, a.stop_free_gb * GIB)
        finally:
            subprocess.run(['docker', '--context', 'rootless', 'rmi', image], check=False)


if __name__ == '__main__':
    main()
