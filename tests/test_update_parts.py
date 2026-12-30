"""tools/update/parts.py: one search for a root as a folder, a tar and an ext4 image."""
# SPDX-License-Identifier: GPL-2.0-only
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest

from tests.ext4_fixture import ext4
from tools.update import over_ssh, parts

PROJECT = Path(__file__).resolve().parents[1]

FILES = {'etc/passwd': b'root:x:0:0\nmogrix:x:990:990\n', 'usr/bin/other': b'\0MOGRIX_FB_FD /run/mogrix/appd.sock\0',
         'usr/bin/freeaptxdec': b'x', 'usr/lib/libfreeaptx.so.0.2.2': b'x', 'usr/sbin/y2-platform': b'S89mogrix-appd',
         'usr/share/reborn/lastfm-api.json': b'{}', 'etc/y2linux/versions.json': b'{"a": 1}'}
FOUND = {'launcher': ['etc/passwd', 'usr/bin/other'], 'aptx': ['usr/bin/freeaptxdec', 'usr/lib/libfreeaptx.so.0.2.2'],
         'lastfm': ['usr/share/reborn/lastfm-api.json'], 'reports': [], 'sync': [], 'player': []}


class Parts(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root, self.tree = Path(temp.name), Path(temp.name) / 'tree'
        for name, body in FILES.items():
            (self.tree / name).parent.mkdir(parents=True, exist_ok=True)
            (self.tree / name).write_bytes(body)
        self.tree.joinpath('usr/lib/libz.so').symlink_to('/nowhere')

    def test_the_player_and_the_tools_look_for_the_same_files(self):
        source = (PROJECT / 'platform/crates/y2-platform/src/commands/service/update/staging.rs').read_text()
        table = source.split('const PARTS:', 1)[1].split('];', 1)[0]
        self.assertEqual({name.lower(): path for name, path in re.findall(r'PrivatePart::(\w+),\s*"/([^"]+)"', table)},
                         parts.PARTS)
        self.assertEqual(set(over_ssh.LOST), set(parts.PARTS))

    def test_the_player_and_the_core_name_the_record_of_upstreams_index_alike(self):
        core = (PROJECT / 'tools/update/core.c').read_text().split('FIRST_INDEX_KEY "', 1)[1].split('"', 1)[0]
        self.assertIn(f'FIRST_INDEX_KEY: &str = "{core}";', (
            PROJECT / 'platform/crates/y2-platform/src/commands/service/update/staging.rs').read_text())

    def test_a_folder_a_tar_and_an_image_give_the_same(self):
        with tarfile.open(self.root / 'r.tar', 'w') as tar:
            tar.add(self.tree, '.')
        (self.root / 'r.img').write_bytes(ext4(bytearray(1 << 20), FILES))
        with tarfile.open(self.root / 'r.tar') as tar:
            for files in (parts.folder(self.tree), parts.tar(tar), parts.ext4(self.root / 'r.img')):
                self.assertEqual(parts.search(files), FOUND)
        # A trace elsewhere is no launcher.
        self.assertEqual(parts.carried(FOUND), ['aptx', 'lastfm'])

    def test_the_launcher_and_the_player_that_uses_it_come_together(self):
        appd, player = 'usr/sbin/mogrix-appd', 'usr/bin/reborn'
        socket, public = b'\0/run/mogrix/appd.sock\0', b'\0/run/mogrix/other MOGRIX_FB_FD\0'

        def carried(files):
            return parts.carried(parts.search((name, lambda body=body: body) for name, body in files.items()))
        self.assertEqual(carried({appd: b'x', player: socket}), ['launcher'])
        self.assertEqual(carried({player: public}), [])
        for files, words in (({appd: b'x', player: public}, 'its player cannot open apps'),
                             ({appd: b'x'}, 'its player cannot open apps'),
                             ({player: socket}, 'without the app launcher')):
            with self.subTest(files), self.assertRaisesRegex(ValueError, words):
                carried(files)

    def test_music_sync_is_a_part_of_its_own(self):
        found = parts.search([('usr/bin/ponticello-pull', None), ('usr/share/ponticello/x', None)])
        self.assertEqual(found['sync'], ['usr/bin/ponticello-pull', 'usr/share/ponticello/x'])
        self.assertEqual(parts.carried(found), ['sync'])
        self.assertEqual(parts.carried(parts.search([('usr/share/ponticello/x', None)])), [])

    @unittest.skipUnless(shutil.which('mkfs.ext4'), 'needs e2fsprogs')
    def test_an_image_of_mkfs_reads_as_the_folder(self):
        big = os.urandom(3 << 20) + b'mogrix-app host'
        (self.tree / 'usr/bin/big').write_bytes(big)
        with (self.tree / 'usr/bin/holes').open('wb') as holes:
            for n in range(1, 40):  # more pieces than an inode has room for
                holes.seek(n * 65536)
                holes.write(b'x')
        for n in range(700):  # a folder of many blocks, with an index
            (self.tree / 'etc' / f'a-file-with-a-long-name-{n:04}').write_bytes(b'')
        for more in ('', '64bit', '^64bit'):
            image = self.root / 'r.img'
            image.unlink(missing_ok=True)
            subprocess.run(['mkfs.ext4', '-q', '-d', str(self.tree), *(['-O', more] if more else []), str(image), '64M'],
                           check=True)
            read = {name: body and body() for name, body in parts.ext4(image) if name != 'lost+found'}
            self.assertEqual(read, {name: body and body() for name, body in parts.folder(self.tree)})

    def test_what_is_no_filesystem_is_refused(self):
        whole = bytes(ext4(bytearray(1 << 20), FILES))
        for name, raw in (('empty', b''), ('zeros', bytes(1 << 20)), ('cut', whole[:3 * 4096])):
            (self.root / name).write_bytes(raw)
            with self.subTest(name), self.assertRaises(ValueError):
                parts.search(parts.ext4(self.root / name))

    def test_both_versions_files_say_what_the_root_carries(self):
        beside = self.root / 'versions.json'
        beside.write_text('{"a": 1}')
        parts.main(self.tree, beside)
        self.assertEqual(json.loads(beside.read_text()), {'a': 1, 'carries': ['aptx', 'lastfm']})
        self.assertEqual(beside.read_text(), (self.tree / parts.VERSIONS).read_text())


if __name__ == '__main__':
    unittest.main()
