#!/usr/bin/env python3
"""Build the image with BuildKit (docker context "rootless") from two commits.

The quality limits are checked first and alone, before anything is compiled. Then the kernel is
built, alone too, then the short checks and the tests' FFmpeg, then everything else with the
platform's and Reborn's checks beside it. No more than 12 jobs run, the checks' counted, and no more
than there are processors (helpers/jobs.sh, check_jobs.sh); --jobs lowers that. The first check that
fails ends the build, which names it last: no output exists without every check's stamp.
--fresh-tests makes the checks run again although nothing changed, as a release does.
The archives of the packages are looked for before anything is started (archives.py): a package's
step has no network.
Everything the build is given comes from the commits (contexts.py) or from host folders. The
commits lock the files of downloads and buildroot-dl by hash, and the Rust archives, which are
fetched here and checked again inside. The files of the locked environment are compared inside
with a fresh unpack of the locked archives (helpers/env.py says what is left out).

The owner's keys are variables, never files: Y2_LASTFM_API_KEY with Y2_LASTFM_SHARED_SECRET, and
Y2_REPORT_UPLOAD_KEY. BuildKit is not given them: the root leaves it without keys, and the
packaging container of --package reads them from stdin and renders them into it
(helpers/keyroot.py). A public package has none: with one set it is refused.
"""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import tomllib

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.image import archives, contexts, package  # noqa: E402
from tools.image.helpers import key_files, rust  # noqa: E402
from tools.production import source_notice  # noqa: E402

HERE = Path(__file__).resolve().parents[2]
GIB = 1 << 30
JOBS = 12  # as helpers/jobs.sh, helpers/check_jobs.sh and the kernel's step
FEWEST = 6  # steps side by side: two checks, four branches
# What is built, in this order, unless --target names one stage. output needs every check's stamp.
TARGETS = ('quality-test', 'kernel-out', 'early', 'output')
# The step BuildKit repeats after a failure: " > [rootfs 12/12] RUN ...:".
FAILED = re.compile(rb'^ > \[(\S+) +\d+/\d+\] ')
# The checks that need no kernel and no Buildroot, and the host folders each reads. In another
# docker (--docker-context) they are given these alone and an empty folder for every other one.
CHECKS = {'quality-test': (), 'platform-test': ('rust-dist',), 'reborn-test': ('rust-dist', 'dl')}


def text(repo, *args):
    return contexts.git(repo, *args).decode().strip()


def resolved(repo, commit):
    return text(repo, 'rev-parse', '--verify', commit + '^{commit}')


def builder_of(linux, commit, named):
    """The commit of our tools/image to build with. Not named, it is HEAD, and the image's commit
    must have the same files: a fix there that nobody uses looks like a fix that does not work."""
    builder = resolved(HERE, named or 'HEAD')
    if not named:
        ours, wanted = (text(repo, 'ls-tree', '-d', at, 'tools/image')
                        for repo, at in ((HERE, builder), (linux, commit)))
        if ours != wanted:
            raise SystemExit(f'tools/image differs: {HERE} is at {builder[:12]}, the image is of '
                             f'{commit[:12]}. Start build.py in a checkout of {commit[:12]}, or '
                             'name the one to use with --builder-commit')
    return builder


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


def rust_folder(linux, linux_commit, reborn, reborn_commit, rust_cache):
    """The folder of the locked Rust archives; those that are missing are fetched."""
    lock = json.loads(committed(linux, linux_commit, 'tools/build/rust-toolchain.lock.json'))
    channel = tomllib.loads(committed(reborn, reborn_commit, 'rust-toolchain.toml'))
    wanted = channel['toolchain']['channel']
    if wanted != lock['version']:
        raise contexts.Refused(f'Reborn asks for Rust {wanted}, the lock pins {lock["version"]}')
    dist = rust_cache / lock['version']
    rust.fetch(lock, dist)
    return dist


def check_folders(target, none, linux, linux_commit, reborn, reborn_commit, cache, rust_cache):
    """host_folders for one of CHECKS: what it does not read is the empty folder none."""
    none.mkdir(exist_ok=True)
    folders = dict.fromkeys(('downloads', 'dl', 'env', 'apks', 'rust-dist'), none)
    if 'dl' in CHECKS[target]:
        folders['dl'] = cache / 'buildroot-dl'
    if 'rust-dist' in CHECKS[target]:
        folders['rust-dist'] = rust_folder(linux, linux_commit, reborn, reborn_commit, rust_cache)
    return folders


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
    dist = rust_folder(linux, linux_commit, reborn, reborn_commit, rust_cache)
    return {'downloads': cache / 'downloads', 'dl': cache / 'buildroot-dl', 'env': env,
            'apks': cache / 'apks', 'rust-dist': dist}


def command(folder, target, args, named, out, tag=None, docker='rootless'):
    """The docker command for one target of the contexts under folder."""
    line = ['docker', '--context', docker, 'build', '--progress=plain',
            '-f', str(folder / 'image/Dockerfile'), '--target', target]
    for name, path in named.items():
        line += ['--build-context', f'{name}={path}']
    for name, value in args.items():
        line += ['--build-arg', f'{name}={value}']
    if tag:
        # The image is read once and removed: compressing its layers takes longer than copying them.
        return line + ['--output', f'type=docker,name={tag},compression=uncompressed']
    line += ['--output', f'type=local,dest={out}' if out else 'type=cacheonly']
    return line


def job_number(value):
    """The number of --jobs."""
    if value.isascii() and value.isdigit() and FEWEST <= int(value) <= JOBS:
        return int(value)
    raise argparse.ArgumentTypeError(f'{value} is not a number from {FEWEST} to {JOBS}: six steps run '
                                     'side by side, each with one job at least')


def jobs(a):
    """The build argument of --jobs. None for the default: the number is part of the stages' keys,
    so another one builds the kernel, our packages and the root again (the same bytes) and runs
    the checks again."""
    return {} if a.jobs == JOBS else {'JOBS': str(a.jobs)}


def free(path):
    """Free bytes of the file system path is (or will be) on."""
    path = Path(path).resolve()
    while not path.exists():
        path = path.parent
    return shutil.disk_usage(path).free


def pass_on(stream, failed):
    """Write each line of stream to our stderr; the steps that failed are added to failed."""
    with stream:
        for line in stream:
            sys.stderr.write(line.decode(errors='replace'))
            sys.stderr.flush()
            if found := FAILED.match(line):
                failed.append(found[1].decode(errors='replace'))


def watch(line, disk, floor, data=None, named=False):
    """Run line; stop it (it alone) when the free space falls under floor or we are stopped.
    data, if given, is written to its stdin, which is then closed. named: line is a docker build;
    the step it failed in is said last."""
    process = subprocess.Popen(line, stdin=None if data is None else subprocess.PIPE,
                               stderr=subprocess.PIPE if named else None)
    failed = []
    if named:
        reader = threading.Thread(target=pass_on, args=(process.stderr, failed), daemon=True)
        reader.start()
    try:
        if data is not None:
            # A program that ended without reading: its exit status says what happened.
            with contextlib.suppress(BrokenPipeError):
                process.stdin.write(data)
            with contextlib.suppress(BrokenPipeError):
                process.stdin.close()
        while process.poll() is None:
            if free(disk) < floor:
                raise SystemExit(f'stopped: under {floor // GIB} GB free')
            time.sleep(5)
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait()
        if named:
            reader.join(10)
    if process.returncode:
        if failed:
            check = ' (a check)' if failed[0].endswith(('-check', '-test')) else ''
            print(f'FAILED: {failed[0]}{check}. Nothing was exported.', file=sys.stderr, flush=True)
        raise SystemExit(process.returncode)


def quiet(line):
    """A docker command of the cleanup: it runs whatever it finds."""
    subprocess.run(line, check=False, capture_output=True)


def image_number(value):
    if not (value.isdecimal() and int(value) < 100):
        raise argparse.ArgumentTypeError(f'{value} is not a number from 0 to 99: upstream counts its releases in '
                                         'hundreds, and a higher one here would refuse its next')
    return int(value)


def empty(folder):
    for path in folder.iterdir():
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path)
        else:
            path.unlink()


def pages(linux, reborn):
    """The GitHub page of each checkout's origin, None if it is elsewhere."""
    return {'Y2Linux': source_notice.address(linux), 'Y2Reborn': source_notice.address(reborn)}


def packaged(a, image, keys, stop):
    """Run the packaging container. It alone gets the keys, as one JSON object on its stdin. It
    has a name and is removed however the run ends. After a run that failed, the package folder
    (empty before) is emptied again."""
    name = f'y2-package-{image.rsplit(":", 1)[-1]}-{os.getpid()}'
    line = package.command(image, a.out / 'buildroot/images', a.stock, a.package,
                           a.public_key, a.public, name,
                           pages(a.linux, a.reborn))

    def stopped(number, frame):
        raise SystemExit(128 + number)

    before = {number: signal.signal(number, stopped)
              for number in (signal.SIGTERM, signal.SIGHUP)}
    done = False
    try:
        watch(line, a.contexts, stop, data=json.dumps(keys).encode())
        done = True
    finally:
        quiet(['docker', '--context', 'rootless', 'rm', '--force', name])
        if not done:
            empty(a.package)
        for number, handler in before.items():
            signal.signal(number, handler)


def parser():
    p = argparse.ArgumentParser(description=__doc__,
                                epilog='Arguments after -- go to docker build.')
    p.add_argument('--linux', type=Path, required=True, help='Y2Linux repository')
    p.add_argument('--linux-commit', default='HEAD')
    p.add_argument('--reborn', type=Path, required=True, help='Y2Reborn repository')
    p.add_argument('--reborn-commit', default='HEAD')
    p.add_argument('--builder-commit', help="commit of this checkout's tools/image, the Dockerfile "
                   'and its helpers (default: HEAD, refused if --linux-commit has other ones)')
    p.add_argument('--contexts', type=Path, required=True, help='folder to make them in')
    p.add_argument('--reuse-contexts', action='store_true', help='build the folder as it is; '
                   'refused if it is of other commits')
    p.add_argument('--out', type=Path, required=True, help='new or empty folder')
    p.add_argument('--cache', type=Path, help="Y2Linux's .cache (default: in --linux)")
    p.add_argument('--rust-cache', type=Path, help='folder for the Rust archives (default: '
                   'rust-dist in --cache)')
    p.add_argument('--target', help='build this one stage only')
    p.add_argument('--docker-context', help='build the --target, one of the checks '
                   f'{", ".join(CHECKS)}, in this docker, given only the host folders it reads; '
                   'nothing is written to --out')
    p.add_argument('--fresh-tests', action='store_true', help='run every check again although '
                   'nothing changed (TEST_RUN is part of their keys)')
    p.add_argument('--jobs', type=job_number, default=JOBS, metavar='N',
                   help=f"no more than N jobs in all, the checks' counted ({FEWEST} to {JOBS}, default "
                   f"{JOBS}), and never more than processors. N is part of the stages' keys: another "
                   'one builds the kernel, our packages and the root once more and runs the checks '
                   'again (the same bytes)')
    p.add_argument('--image-number', type=image_number, default=0, metavar='N', help='added to '
                   "release.json's update_sequence (0 to 99, default 0). A player takes an update only "
                   'with a higher one than it has: count up from image to image, and start again at 1 '
                   'when release.json has a new one')
    p.add_argument('--public', action='store_true', help='public codec set (no aptX); with '
                   '--package also the public package (no SSH key, no local paths)')
    p.add_argument('--package', type=Path, help='also package into this new or empty folder')
    p.add_argument('--stock', type=Path, help='unpacked stock firmware folder, for --package')
    p.add_argument('--public-key', type=Path, help="owner's SSH public key, for --package")
    p.add_argument('--min-free-gb', type=float, default=12)
    p.add_argument('--stop-free-gb', type=float, default=8)
    return p


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    # Out of the environment before anything is started: only the packaging container gets them.
    keys = key_files.take()
    cut = argv.index('--') if '--' in argv else len(argv)
    a, extra = parser().parse_args(argv[:cut]), argv[cut + 1:]
    if a.docker_context and a.target not in CHECKS:
        raise SystemExit(f'--docker-context needs --target, one of the checks {", ".join(CHECKS)}')
    if free(a.contexts) < a.min_free_gb * GIB:
        raise SystemExit(f'under {a.min_free_gb:g} GB free at {a.contexts}: not started')
    if a.out.exists() and any(a.out.iterdir()):
        raise SystemExit(f'{a.out}: not empty; old files would stay beside the new ones')
    if a.package:
        if a.target:
            raise SystemExit('--package needs the whole build, not one --target')
        if not a.stock or not a.stock.is_dir():
            raise SystemExit('--package needs --stock, the stock firmware folder')
        package.check_key(a.public_key, a.public)
        if a.package.exists() and any(a.package.iterdir()):
            raise SystemExit(f'{a.package}: not empty')
        if a.public and None in pages(a.linux, a.reborn).values():
            raise SystemExit('a public package names its source: origin of --linux and --reborn '
                             'must be on GitHub')
        if a.public and keys:
            raise SystemExit(f'{", ".join(keys)}: set, and a public package has no keys')
        key_files.say(key_files.render(keys))
    elif keys:
        print(f'{", ".join(keys)}: set, but without --package nothing gets them', flush=True)
    # Each name is looked up once: a commit made while this runs must not name the build.
    linux, reborn = resolved(a.linux, a.linux_commit), resolved(a.reborn, a.reborn_commit)
    builder = builder_of(a.linux, linux, a.builder_commit)
    try:
        if a.reuse_contexts:
            contexts.check_stamp(a.contexts, linux, reborn, builder)
        else:
            contexts.make(a.linux, linux, a.reborn, reborn, HERE, builder, a.contexts)
        args = arguments(a.linux, linux, a.reborn, reborn)
        args.update(jobs(a))
        args['VARIANT'] = 'public' if a.public else 'private'
        args['IMAGE_NUMBER'] = str(a.image_number)
        if a.fresh_tests:
            args['TEST_RUN'] = f'{time.time_ns()}-{os.getpid()}'
        if a.docker_context:
            args['ALONE'] = '1'
        named = {'proj': a.contexts / 'proj', 'reborn': a.contexts / 'reborn'}
        cache = (a.cache or a.linux / '.cache').resolve()
        given = (a.linux, linux, a.reborn, reborn, cache,
                 (a.rust_cache or cache / 'rust-dist').resolve())
        folders = (check_folders(a.target, a.contexts / 'none', *given) if a.docker_context
                   else host_folders(*given))
        named.update(folders)
        for folder in folders.values():
            contexts.check_folder(folder)
        if a.target not in (*CHECKS, 'kernel-out'):
            archives.check(a.contexts / 'proj', a.contexts / 'reborn', folders['downloads'], folders['dl'],
                           a.contexts)
    except contexts.Refused as error:
        raise SystemExit(f'refused: {error}') from None
    def docker(target, out=None, tag=None):
        line = command(a.contexts, target, args, named, out, tag,
                       a.docker_context or 'rootless') + extra
        line.append(str(a.contexts / 'image'))
        print(' '.join(line), flush=True)
        watch(line, a.contexts, a.stop_free_gb * GIB, named=True)

    targets = [a.target] if a.target else [*TARGETS]
    if a.package:
        targets[-1] = 'output-and-package'  # the same files; the package's stage beside the checks
    for target in targets:
        written = (a.target or target == targets[-1]) and not a.docker_context
        docker(target, a.out if written else None)
    if a.package:
        if not a.public:
            subprocess.run(['ssh-keygen', '-lf', str(a.public_key)], check=True)
        image = 'y2-package:' + args['GIT_COMMIT'][:12]
        docker('package', tag=image)
        a.package.mkdir(parents=True, exist_ok=True)
        try:
            packaged(a, image, keys, a.stop_free_gb * GIB)
        finally:
            quiet(['docker', '--context', 'rootless', 'rmi', image])


if __name__ == '__main__':
    main()
