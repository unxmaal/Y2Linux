"""Rust from the official archives: fetched and checked on this machine, unpacked in the build."""
import hashlib
import io
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
import unittest

from tests.test_image_contexts import commit
from tests.test_image_dockerfile import stages, text_of
from tools.image import build, contexts
from tools.image.helpers import rust

ROOT = Path(__file__).resolve().parents[1]
NAME = 'rustc-1.0.0-x86_64-unknown-linux-gnu'


def archive(path, files):
    with tarfile.open(path, 'w:xz') as out:
        for name, text in files.items():
            entry = tarfile.TarInfo(name)
            entry.size, entry.mode = len(text), 0o755 if '/bin/' in name else 0o644
            out.addfile(entry, io.BytesIO(text.encode()))


def lock_of(*paths):
    return {'version': '1.0.0', 'packages': [
        {'url': path.as_uri(), 'sha256': hashlib.sha256(path.read_bytes()).hexdigest()}
        for path in paths]}


class Archives(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        (self.root / 'web').mkdir()
        self.served = self.root / 'web' / (NAME + '.tar.xz')
        archive(self.served, {
            f'{NAME}/components': 'rustc\nrust-std\n',
            f'{NAME}/install.sh': 'exit 1\n',
            f'{NAME}/rustc/manifest.in': 'file:bin/rustc\n',
            f'{NAME}/rustc/bin/rustc': 'compiler\n',
            f'{NAME}/rust-std/manifest.in': 'dir:lib/rustlib/x\n',
            f'{NAME}/rust-std/lib/rustlib/x/lib/core.rlib': 'core\n'})
        self.lock = lock_of(self.served)
        self.cache = self.root / 'cache'
        self.held = self.cache / self.served.name

    def test_an_archive_is_fetched_once_and_checked(self):
        rust.fetch(self.lock, self.cache)
        self.assertEqual(self.held.read_bytes(), self.served.read_bytes())
        self.served.unlink()
        rust.fetch(self.lock, self.cache)

    def test_a_download_with_another_hash_is_refused_and_not_kept(self):
        self.lock['packages'][0]['sha256'] = '0' * 64
        with self.assertRaisesRegex(SystemExit, 'sha256'):
            rust.fetch(self.lock, self.cache)
        self.assertFalse(self.held.exists())

    def test_a_changed_archive_in_the_cache_is_refused(self):
        rust.fetch(self.lock, self.cache)
        self.held.write_bytes(b'other')
        with self.assertRaisesRegex(SystemExit, 'sha256'):
            rust.fetch(self.lock, self.cache)
        self.assertEqual(self.held.read_bytes(), b'other')

    def test_unpacking_gives_the_components_in_the_toolchain_layout(self):
        rust.fetch(self.lock, self.cache)
        rust.unpack(self.lock, self.cache, self.root / 'toolchain')
        found = sorted(str(p.relative_to(self.root / 'toolchain'))
                       for p in (self.root / 'toolchain').rglob('*') if p.is_file())
        self.assertEqual(found, ['bin/rustc', 'lib/rustlib/x/lib/core.rlib'])
        self.assertTrue((self.root / 'toolchain/bin/rustc').stat().st_mode & 0o100)

    def test_unpacking_checks_the_archives_again(self):
        rust.fetch(self.lock, self.cache)
        self.lock['packages'][0]['sha256'] = '0' * 64
        with self.assertRaisesRegex(SystemExit, 'sha256'):
            rust.unpack(self.lock, self.cache, self.root / 'toolchain')
        self.assertFalse((self.root / 'toolchain').exists())


class Lock(unittest.TestCase):
    def test_compiler_standard_libraries_rustfmt_and_clippy_are_pinned(self):
        lock = json.loads((ROOT / 'tools/build/rust-toolchain.lock.json').read_text())
        host, arm = 'x86_64-unknown-linux-gnu', 'armv7-unknown-linux-gnueabihf'
        self.assertEqual(sorted((p['package'], p['target']) for p in lock['packages']), sorted([
            ('rustc', host), ('cargo', host), ('rust-std', host), ('rust-std', arm),
            ('rustfmt-preview', host), ('clippy-preview', host)]))


@unittest.skipUnless(shutil.which('git'), 'needs git')
class HostFolders(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.repo, self.cache, self.dist = root / 'repo', root / 'cache', root / 'dist'
        served = root / 'x.tar.xz'
        archive(served, {'x/components': '\n'})
        locks = {'tools/build/inputs.lock.json': '{}',
                 'tools/build/connectivity-host.lock.json': '{}',
                 'tools/build/rust-toolchain.lock.json': json.dumps(lock_of(served))}
        self.head = commit(self.repo, {**locks,
                                       'rust-toolchain.toml': '[toolchain]\nchannel="1.0.0"\n'})
        fingerprint = hashlib.sha256(b'{}{}').hexdigest()
        env = self.cache / ('environment-m5-' + fingerprint[:12])
        env.mkdir(parents=True)
        (env / '.y2-build-lock').write_text(fingerprint + '\n')

    def folders(self):
        return build.host_folders(self.repo, self.head, self.repo, self.head, self.cache,
                                  self.dist)

    def test_the_build_gets_the_checked_archives_of_the_locked_version(self):
        found = self.folders()
        self.assertEqual(found['rust-dist'], self.dist / '1.0.0')
        self.assertTrue((self.dist / '1.0.0/x.tar.xz').is_file())
        self.assertNotIn('rust', found)

    def test_a_reborn_that_asks_for_another_version_is_refused(self):
        self.head = commit(self.repo, {'rust-toolchain.toml': '[toolchain]\nchannel="2.0.0"\n'})
        with self.assertRaisesRegex(contexts.Refused, '2.0.0'):
            self.folders()

    def test_the_hosts_rustup_folder_is_not_an_option(self):
        options = [o for a in build.parser()._actions for o in a.option_strings]
        self.assertNotIn('--rustup', options)
        self.assertIn('--rust-cache', options)


class Stage(unittest.TestCase):
    def test_the_archives_are_unpacked_in_a_stage_without_network(self):
        run = [rest for word, rest in stages()['rust'][1] if word == 'RUN']
        self.assertEqual(len(run), 1)
        self.assertIn('--network=none', run[0])
        self.assertIn('from=rust-dist', run[0])
        self.assertIn('rust.py unpack', run[0])
        self.assertTrue(contexts.listed('tools/build/rust-toolchain.lock.json'))

    def test_the_compiler_stays_where_the_stages_look_for_it(self):
        for name in ('platform', 'reborn-build'):
            for part in ('bin', 'lib'):
                self.assertIn(f'--mount=type=bind,from=rust,source=/toolchain/{part},'
                              f'target=/opt/rust/{part}', text_of(name))
