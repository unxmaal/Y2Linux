"""The first-install archive: made by Python in the form Info-ZIP's `zip -q -r -6` gave it."""
# SPDX-License-Identifier: GPL-2.0-only
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tracemalloc
import unittest
from unittest import mock
import zipfile

from tools.production import release

EPOCH = 1788543117
NAME = 'Y2Linux-1.0.0-beta.9.3.71-first-install'
FOLDER, FILE = 0o40755 << 16 | 0x10, 0o100644 << 16
STORED, DEFLATED = zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED
# The central directory of upstream's baseline-324, read from GitHub on 2026-12-27: every entry has
# system 3 (Unix), version 30, and one of these three forms (external attributes, method, version
# needed). The file that is stored is the only one deflate does not make smaller.
RECORDED = {
    (FOLDER, STORED, 10): ['', 'metadata/'],
    (FILE, STORED, 10): ['metadata/kernel-source-commit'],
    (FILE, DEFLATED, 20): [
        'metadata/partitions.json', 'metadata/storage-addressing.json', 'metadata/readback-plan.json',
        'metadata/layout.json', 'metadata/rescue-manifest.json', 'metadata/versions.json',
        'metadata/storage04-production-platform.md', 'metadata/update-model.md', 'metadata/partition-audit.md',
        'metadata/buildroot-inputs.lock.json', 'metadata/kernel-inputs.lock.json', 'metadata/kernel.config',
        'metadata/buildroot.config', 'metadata/kernel-COPYING', 'metadata/Buildroot-COPYING',
        'metadata/source-notice.md', 'Y2ROOT.img', 'BOOTIMG.img', 'Y2DATA.img', 'MT6582_Android_scatter.txt',
        'MT6582_preserve_data_scatter.txt', 'RECOVERY.img', 'install.md', 'recovery.md', 'manifest.json',
        'SHA256SUMS']}


def entries(path):
    with zipfile.ZipFile(path) as archive:
        return {i.filename: (i.external_attr, i.compress_type, i.extract_version, i.create_system,
                             i.create_version, i.flag_bits, archive.read(i)) for i in archive.infolist()}


class FirstInstallArchive(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.folder = self.root / 'first-install'
        for name in sum(RECORDED.values(), []):
            if name and not name.endswith('/'):
                path = self.folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('b4d05c93138ad2292195ef080ccf29221aa96543\n' if name.endswith('commit') else name * 40)
                path.chmod(0o644)
        for folder in (self.folder, self.folder / 'metadata'):
            folder.chmod(0o755)

    def pack(self, name='a.zip'):
        release.pack_zip(self.root / name, self.folder, NAME, EPOCH)
        return self.root / name

    def test_every_entry_as_zip_recorded_it(self):
        made = entries(self.pack())
        wanted = {f'{NAME}/{name}': (*form, 3, 30, 0) for form, names in RECORDED.items() for name in names}
        self.assertEqual({name: entry[:6] for name, entry in made.items()}, wanted)
        for name, entry in made.items():
            path = self.folder / name.removeprefix(NAME + '/')
            self.assertEqual(entry[6], b'' if path.is_dir() else path.read_bytes(), name)

    @unittest.skipUnless(shutil.which('zip'), 'no zip here: the recorded form is compared above')
    def test_every_entry_as_the_zip_here_makes_it(self):
        shutil.copytree(self.folder, self.root / NAME)
        subprocess.run(['zip', '-q', '-r', '-6', 'zip.zip', NAME], cwd=self.root, check=True)
        self.assertEqual(entries(self.pack()), entries(self.root / 'zip.zip'))

    def test_a_folder_comes_before_what_is_in_it_and_the_rest_by_name(self):
        with zipfile.ZipFile(self.pack()) as archive:
            names = archive.namelist()
        self.assertEqual(names, sorted(names))
        self.assertEqual(names[0], NAME + '/')

    def test_only_the_owners_execute_bit_is_kept_of_a_mode(self):
        (self.folder / 'install.md').chmod(0o755)
        (self.folder / 'metadata').chmod(0o700)
        made = entries(self.pack())
        self.assertEqual(made[NAME + '/install.md'][0], 0o100755 << 16)
        self.assertEqual(made[NAME + '/metadata/'][0], FOLDER)

    def test_two_runs_are_the_same_bytes(self):
        first = self.pack().read_bytes()
        again = self.root / 'again'
        for path in sorted(self.folder.rglob('*'), reverse=True):  # other times, other order on the disk
            if path.is_file():
                (again / path.relative_to(self.folder)).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(path, again / path.relative_to(self.folder))
        for folder in (again, again / 'metadata'):
            folder.chmod(0o755)
        for number, path in enumerate(again.rglob('*')):
            os.utime(path, (1000 + number, 1000 + number))
        self.folder = again
        with mock.patch.dict(os.environ, {'TZ': 'Asia/Tokyo'}):
            release.time.tzset()
            try:
                self.assertEqual(self.pack('b.zip').read_bytes(), first)
            finally:
                os.environ.pop('TZ')
                release.time.tzset()
        with zipfile.ZipFile(self.root / 'b.zip') as archive:
            self.assertEqual({i.date_time for i in archive.infolist()}, {(2026, 9, 4, 17, 31, 56)})

    def test_a_large_file_is_streamed(self):
        with (self.folder / 'Y2DATA.img').open('wb') as stream:
            stream.truncate(96 << 20)
        tracemalloc.start()
        try:
            path = self.pack()
            peak = tracemalloc.get_traced_memory()[1]
        finally:
            tracemalloc.stop()
        self.assertLess(peak, 12 << 20)
        with zipfile.ZipFile(path) as archive:
            self.assertEqual(archive.getinfo(NAME + '/Y2DATA.img').file_size, 96 << 20)
            self.assertIsNone(archive.testzip())

    def test_a_file_past_the_old_limit_gets_zip64(self):
        (self.folder / 'Y2ROOT.img').write_bytes(bytes(3 << 20))
        with mock.patch.object(zipfile, 'ZIP64_LIMIT', 2 << 20):
            path = self.pack()
        with zipfile.ZipFile(path) as archive:
            root = archive.getinfo(NAME + '/Y2ROOT.img')
            self.assertEqual((root.extract_version, root.file_size), (45, 3 << 20))
            self.assertEqual(archive.read(root), bytes(3 << 20))


if __name__ == '__main__':
    unittest.main()
