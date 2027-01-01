"""A made-up release build for the tests of release.py: small files in place of the images, and
stand-ins for every program."""
# SPDX-License-Identifier: GPL-2.0-only
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tarfile
import tempfile
import unittest
from unittest import mock

from tests.ext4_fixture import ext4
from tools.production import release, toolchain_sources
from tools.update import package

LINUX, REBORN = 'a' * 40, 'b' * 40
VERSIONS = {'release_version': '1.0.0-beta.5', 'rootfs_version': '2026.08-platform-v1.7', 'build_id': 'B',
            'update_sequence': 700, 'kernel_version': '6.18.56-y2linux-1.0.0-beta.5', 'reborn_version': '1.0.0',
            'build_git_commit': LINUX, 'reborn_source_commit': REBORN, 'edition': 'public', 'carries': []}
KEY_ID = 'made-up'
# What an image that offers no updates says about them.
NO_UPDATES = {
    'etc/y2linux/capabilities.json': '{"capabilities": {"ota": {"enabled": false}}}',
    'etc/y2linux/update-channel.json': '{"name": "none"}',
    'etc/y2linux/update-trust.json':
        '{"keys": [{"id": "platform-v1-release", "purpose": "release", "status": "active"}]}',
}


def boot(name, label):
    """The least a boot image needs for package.py to know it."""
    head = bytearray(2048)
    head[:8], head[8:12], head[48:48 + len(name)] = b'ANDROID!', struct.pack('<I', 2048), name
    return bytes(head) + bytes(2048) + bytes(8) + label.ljust(32, b'\0') + bytes(4096)


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode())


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def names(folder):
    return sorted(path.relative_to(folder).as_posix() for path in Path(folder).rglob('*') if not path.is_dir())


BOOTIMG, RECOVERY = boot(b'Y2Linux-M1', b'ROOTFS'), boot(b'Y2Recovery-1', b'RECOVERY')
ROOT = bytes(ext4(bytearray(b''.join(struct.pack('<I', n) + bytes(65532) for n in range(130))
                            + b'end of the root'.ljust(4096, b'.'))))


class ReleaseCase(unittest.TestCase):
    """self.build() is `release.py build` with the slow steps replaced by files."""

    more_in_root = {}

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.project, self.out = self.root / 'Y2Linux', self.root / 'Y2Linux/out'
        self.workspace = self.out / 'build'
        write(self.project / 'buildroot/inputs.lock.json', '{"version": "2026.02", "source_date_epoch": 1700000000}')
        write(self.project / '.cache/downloads/linux-6.18.56.tar.xz', 'linux')
        for lock, name in (('inputs.lock.json', 'a-1.apk'), ('connectivity-host.lock.json', 'b-2.apk')):
            write(self.project / '.cache/apks' / name, name)
            found = {'name': name, 'sha256': digest(self.project / '.cache/apks' / name)}
            write(self.project / 'tools/build' / lock, json.dumps({'apk_packages': [found]}))
        write(self.workspace / 'buildroot/.config', '')
        self.toolchain = self.root / 'Y2Linux-sources-toolchain-0123456789ab.tar'
        write(self.toolchain, 'toolchain')
        self.stock = self.root / 'stock'
        self.stock.mkdir()
        self.steps = []
        for patch in (mock.patch.object(release, 'PROJECT', self.project),
                      mock.patch.object(release, 'REBORN', self.root / 'Y2Reborn'),
                      mock.patch.object(release, 'OUT', self.out),
                      mock.patch.object(release, 'WORKSPACE', self.workspace),
                      mock.patch.object(toolchain_sources, 'archive', lambda: self.toolchain)):
            patch.start()
            self.addCleanup(patch.stop)
        self.key = self.root / 'keys/throwaway.key'
        self.make_key()

    def make_key(self):
        """A key made here. Where libsodium is missing, as in the build container, a stand-in
        signs: what the release is made of does not depend on which."""
        self.key.parent.mkdir(mode=0o700)
        try:
            library = package.sodium()
        except RuntimeError:
            library = None
        if library:
            # Looking for the library starts programs on Linux; what is signed later starts none.
            sodium = mock.patch.object(package, 'sodium', lambda: library)
            self.public = bytes.fromhex(self.new_key(library))
        else:
            write(self.key, os.urandom(64))
            self.key.chmod(0o600)
            self.public = None
            half = mock.patch.object(package, 'public_half', lambda private: hashlib.sha256(
                package.secret_key(private).raw).digest())
            half.start()
            self.addCleanup(half.stop)
            sodium = mock.patch.object(package, 'sign', lambda raw, private: hashlib.sha512(
                Path(private).read_bytes() + raw).digest())
        sodium.start()
        self.addCleanup(sodium.stop)
        self.trust = self.root / 'trust.json'
        self.trusted = {'id': KEY_ID, 'purpose': 'release', 'status': 'active', 'minimum_sequence': 1,
                        'maximum_sequence': 2147483647, 'allow_downgrade': False,
                        'public_key_hex': (self.public or hashlib.sha256(self.key.read_bytes()).digest()).hex()}
        self.write_trust(self.trusted)

    def write_trust(self, *keys, **more):
        self.trust.write_text(json.dumps({'schema': 1, 'keys': list(keys), **more}))

    def new_key(self, library):
        import ctypes
        public, secret = ctypes.create_string_buffer(32), ctypes.create_string_buffer(64)
        self.assertEqual(library.crypto_sign_keypair(public, secret), 0)
        write(self.key, secret.raw)
        self.key.chmod(0o600)
        return public.raw.hex()

    def step(self, _, name, argv, env=None, log=None):
        argv = [str(part) for part in argv]
        self.steps.append(argv)
        if name == 'build':
            write(self.workspace / 'versions.json', json.dumps(VERSIONS))
            self.fill_root()
            legal = self.workspace / 'buildroot/legal-info'
            for path in ('sources/zlib-1/zlib.tar.gz', 'sources/y2-update-1/core.c', 'sources/reborn-1/r.tar',
                         'host-sources/m4-1/m4.tar.xz', 'manifest.csv', 'host-manifest.csv', 'licenses.txt'):
                write(legal / path, path)
        elif name == 'production-tests':
            write(self.out / 'release-7/receipts/production-tests.log', 'Ran 3 tests in 1s\n\nOK\n')
        elif name == 'package':
            update = Path(argv[argv.index('--output') + 1])
            for path, data in (('BOOTIMG.img', BOOTIMG), ('Y2ROOT.img', ROOT), ('manifest.json', '{}'),
                               ('recovery-install/RECOVERY.img', RECOVERY), ('fallback/Y2ROOT.img', 'old root'),
                               ('metadata/versions.json', json.dumps(VERSIONS))):
                write(update / path, data)
            write(update / 'SHA256SUMS', ''.join(f'{digest(update / path)}  {path}\n' for path in names(update)))
        elif name == 'first-install-package':
            first = Path(argv[argv.index('--output') + 1])
            for path, data in (('BOOTIMG.img', BOOTIMG), ('Y2ROOT.img', ROOT), ('RECOVERY.img', RECOVERY),
                               ('Y2DATA.img', 'data'), ('manifest.json', '{}'), ('metadata/versions.json', '{}')):
                write(first / path, data)

    def fill_root(self):
        """What the build leaves of the root file system."""
        images = self.workspace / 'buildroot/images'
        images.mkdir(parents=True, exist_ok=True)
        with tarfile.open(images / 'rootfs.tar', 'w') as tar:
            for name, text in {'etc/hostname': 'y2\n', **NO_UPDATES, 'etc/y2linux/versions.json': json.dumps(VERSIONS),
                               **self.more_in_root}.items():
                entry = tarfile.TarInfo('./' + name)
                entry.size = len(text)
                tar.addfile(entry, io.BytesIO(text.encode()))
            entry = tarfile.TarInfo('./lib/firmware/mediatek/mt6582')
            entry.type, entry.linkname = tarfile.SYMTYPE, '/data/firmware/mt6582'
            tar.addfile(entry)

    def run_main(self, *argv):
        with mock.patch('sys.argv', ['release.py', *map(str, argv)]), \
                contextlib.redirect_stdout(io.StringIO()) as said:
            release.main()
        return said.getvalue()

    def build(self, *more):
        base = self.root / 'base'
        with mock.patch.object(release, 'git', lambda *_: ''), \
                mock.patch.object(release, 'contract_difference', lambda: None), \
                mock.patch.object(release.Steps, 'run', lambda *a, **k: self.step(*a, **k)), \
                mock.patch.object(release, 'firmware_free', lambda images, _: {p.name: False for p in images}), \
                self.alone():
            said = self.run_main('build', '--label', '7', '--stock', self.stock, '--base-package', base,
                                 '--no-prune', *more)
        self.unsigned = self.out / 'release-7/unsigned'
        return said

    def alone(self):
        """No program and no connection from here on."""
        def refuse(*what, **_):
            raise AssertionError(f'started {what}')
        with contextlib.ExitStack() as stack:
            for owner, name in ((subprocess, 'run'), (subprocess, 'Popen'), (os, 'system'), (socket, 'socket')):
                stack.enter_context(mock.patch.object(owner, name, refuse))
            return stack.pop_all()

    def sign(self, *more, label='7', index=('--first-index',)):
        with self.alone():
            return self.run_main('sign', '--label', label, '--key', self.key, '--key-id', KEY_ID,
                                 '--trust', self.trust, *index, *more)
