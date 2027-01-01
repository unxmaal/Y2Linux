#!/usr/bin/env python3
"""The image build's contexts, made from committed files of given commits only.

PROJECT is the one list of what the build takes from Y2Linux. Reborn and this folder's build
files are taken whole, the host folders as they are (see build.py for what is locked by hash).
"""
import fnmatch
import os
from pathlib import Path
import shutil
import subprocess


class Refused(Exception):
    pass


# Path in Y2Linux, and the stages that take it ("arguments": build.py reads it for build args).
# kernel/platform also holds connectivity/{protocol,calibration}.h, which the small programs take.
PROJECT = (
    ('buildroot/Config.in', 'br-config rootfs'),
    ('buildroot/configs/y2_production_defconfig', 'br-config'),
    ('buildroot/inputs.lock.json', 'br-source, arguments'),
    ('buildroot/patches', 'br-source'),
    ('buildroot/external.desc', 'third-party branches rootfs'),
    ('buildroot/external.mk', 'third-party branches rootfs'),
    ('buildroot/board', 'third-party rootfs'),
    ('buildroot/package', 'third-party small tailscale fonts platform reborn-build rootfs'),
    ('platform', 'platform rootfs legal-run'),
    ('initramfs', 'observer rootfs'),
    ('kernel/patches', 'kernel-patched images'),
    ('kernel/platform', 'kernel-source kernel-base kernel small images'),
    ('kernel/audio', 'kernel-source kernel'),
    ('kernel/usb', 'kernel programs observer'),
    ('kernel/diagnostic', 'kernel programs observer'),
    ('kernel/config/production.config', 'kernel-base rootfs'),
    ('tools/build/check_config.py', 'kernel-base kernel-check'),
    ('tools/build/inputs.lock.json', 'env-unpack, arguments, package'),
    ('tools/build/connectivity-host.lock.json', 'env-unpack, arguments'),
    ('tools/build/prepare.py', 'env-unpack'),
    ('tools/build/rust-toolchain.lock.json', 'rust, arguments'),
    ('tools/connectivity', 'small legal-run'),
    ('tools/graphics', 'programs small legal-run'),
    ('sdk', 'legal-run'),
    ('tools/update', 'small rootfs root-test package legal-run'),
    ('tools/usb', 'small legal-run'),
    ('tools/development/fbtest.c', 'programs'),
    ('tools/development/abi-check.c', 'programs'),
    ('tools/development/audio-fixtures.py', 'programs'),
    ('tools/production/prepare.py', 'br-source'),
    ('tools/production/modernize_buildroot.py', 'br-source'),
    ('tools/production/ffmpeg9.py', 'br-source rootfs root-test ffmpeg-host'),
    ('tools/production/usb-status.c', 'programs'),
    ('tools/production/platform-start.c', 'programs'),
    ('tools/production/check_elf.py', 'legal-run'),
    ('tools/production/check_installed_arm.py', 'legal-run'),
    ('tools/production/offline-charge.c', 'programs'),
    ('tools/production/application.py', 'reborn-build rootfs package'),
    ('tools/production/codec_manifest.py', 'rootfs'),
    ('tools/production/codec-sources.json', 'rootfs'),
    ('tools/production/service_guards.py', 'rootfs'),
    ('tools/production/verify-ffmpeg.py', 'rootfs root-test'),
    ('tools/production/release.json', 'rootfs, arguments'),
    ('kernel/dts', 'images'),
    ('tools/build/dev_initramfs.py', 'images'),
    ('tools/build/dtb.sh', 'images'),
    ('tools/build/bootimage.py', 'images'),
    ('tools/build/regulatory.py', 'images'),
    ('tools/build/run.py', 'images'),
    ('tools/validation', 'images package'),
    ('tools/production/y2-status', 'images'),
    ('tools/production/package.py', 'package'),
    ('tools/production/validate.py', 'package'),
    ('tools/production/layout.py', 'package'),
    ('tools/production/owner_data.py', 'package'),
    ('tools/production/privacy.py', 'package'),
    ('tools/production/system_update.py', 'package'),
    ('tools/production/composition.py', 'package'),
    ('tools/production/boot_update.py', 'package'),
    ('tools/production/source_notice.py', 'package'),
    ('docs/INSTALL.md', 'package'),
    ('docs/RECOVERY-AND-UPDATES.md', 'package'),
    ('docs/architecture', 'package'),
    ('docs/knowledge/storage04-production-platform.md', 'package'),
    ('docs/knowledge/evidence/m5-firmware-inventory.json', 'package'),
    ('tests', 'quality-test platform-test package'),
    ('tools/production/tests.sh', 'quality-test'),
    ('tools/reports/worker/src/index.js', 'platform-test'),
    ('tools/development/platform-contract.py', 'platform-test'),
    ('tools/development/platform-goldens.py', 'platform-test'),
    ('tools/development/platform-gate.sh', 'quality-test'),
    ('tools/development/script-tests.py', 'quality-test'),
    ('tools/development/test-fonts.py', 'reborn-test'),
    ('tools/development/code-quality.py', 'quality-test'),
    ('tools/development/code-quality-baseline.json', 'quality-test'),
)

# Owner keys and the MediaTek radio firmware never enter a build, whatever folder they are in.
REFUSED = ('lastfm-api.json', 'report-upload.json', 'WIFI_RAM_CODE*', 'WMT_SOC.cfg',
           'mt6572_82_patch*', 'modem_*.img', 'mt6627_fm_*.bin')

MARKER = '.y2-contexts'


def listed(path):
    """Whether a path (or COPY pattern) lies within the list."""
    return any(path == entry or path.startswith(entry + '/') or fnmatch.fnmatch(entry, path)
               for entry, _ in PROJECT)


def refuse(name):
    base = name.rsplit('/', 1)[-1]
    if any(fnmatch.fnmatch(base, pattern) for pattern in REFUSED):
        raise Refused(f'{name}: owner keys and radio firmware stay out of the build')


def check_folder(folder):
    """A host folder that is passed to the build as it is."""
    if not Path(folder).is_dir():
        raise Refused(f'{folder}: no such folder')
    for _, folders, files in os.walk(folder):
        for name in folders + files:
            refuse(name)


def git(repo, *args, data=None):
    return subprocess.run(['git', '-C', str(repo), *args], check=True, input=data,
                          capture_output=True).stdout


def tree(repo, commit, paths):
    """(mode, object, path) of every committed file below paths ('.': all)."""
    entries = []
    for wanted in paths:
        out = git(repo, 'ls-tree', '-r', '-z', '--full-tree', commit, '--', wanted)
        if not out:
            raise Refused(f'{wanted}: not in commit {commit} of {repo}')
        for record in out.split(b'\0')[:-1]:
            meta, _, name = record.partition(b'\t')
            mode, kind, blob = meta.decode().split()
            name = os.fsdecode(name)
            if kind != 'blob':
                raise Refused(f'{name}: a {kind}, not a file')
            refuse(name)
            entries.append((mode, blob, name))
    return entries


def export(repo, commit, paths, dest, strip=''):
    """The committed bytes of paths under dest; modes 644 or 755, every time in the commit's second.

    BuildKit keeps the bytes it has of a file whose size and time are unchanged, and two commits can
    have one second (a rebase makes them): so the part of the second is taken from the content."""
    entries = tree(repo, commit, paths)
    time = int(git(repo, 'show', '-s', '--format=%ct', commit))
    blobs = git(repo, 'cat-file', '--batch',
                data=''.join(blob + '\n' for _, blob, _ in entries).encode())
    dest = Path(dest)
    dest.mkdir(parents=True, exist_ok=True)
    folders, offset = {dest}, 0
    for mode, blob, name in entries:
        start = blobs.index(b'\n', offset) + 1
        size = int(blobs[offset:start].split()[2])
        body, offset = blobs[start:start + size], start + size + 1
        path = dest / name.removeprefix(strip)
        path.parent.mkdir(parents=True, exist_ok=True)
        folders.update(parent for parent in path.parents if parent.is_relative_to(dest))
        if mode == '120000':
            path.symlink_to(os.fsdecode(body))
        else:
            path.write_bytes(body)
            path.chmod(0o755 if mode == '100755' else 0o644)
        when = time * 10**9 + int(blob, 16) % 10**9
        os.utime(path, ns=(when, when), follow_symlinks=False)
    for folder in folders:
        folder.chmod(0o755)
        os.utime(folder, (time, time))


def fresh(dest):
    """An empty folder at dest; only one made here before is removed."""
    dest = Path(dest)
    if dest.exists() and any(dest.iterdir()):
        if not (dest / MARKER).is_file():
            raise Refused(f'{dest}: not empty and not made by this script')
        shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)
    (dest / MARKER).touch()


def stamp(dest, *commits):
    """Note in dest which commits its contexts were made of (Y2Linux, Reborn, builder)."""
    (Path(dest) / MARKER).write_text(''.join(commit + '\n' for commit in commits))


def check_stamp(dest, *commits):
    marker = Path(dest) / MARKER
    if not marker.is_file() or marker.read_text().split() != list(commits):
        raise Refused(f'{dest}: made of other commits than the ones asked for')


def make(linux, linux_commit, reborn, reborn_commit, builder, builder_commit, dest):
    """The contexts proj, reborn and image under dest; the commits are full hashes."""
    dest = Path(dest)
    fresh(dest)
    export(linux, linux_commit, [path for path, _ in PROJECT], dest / 'proj')
    export(reborn, reborn_commit, ['.'], dest / 'reborn')
    export(builder, builder_commit, ['tools/image'], dest / 'image', strip='tools/image/')
    stamp(dest, linux_commit, reborn_commit, builder_commit)
