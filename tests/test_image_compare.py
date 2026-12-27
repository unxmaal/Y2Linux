"""Two builds are the same only if nothing an image holds differs, and the difference is named."""
import contextlib
import io
from pathlib import Path
import tarfile
import tempfile
import unittest

from tools.image import compare

XATTR = 'SCHILY.xattr.security.capability'
FILE = {'data': b'one', 'mode': 0o644, 'uid': 0, 'gid': 0, 'mtime': 1000, 'pax_headers': {}}
LINK = {'data': b'', 'type': tarfile.SYMTYPE, 'linkname': 'tool', 'mtime': 1000}
ROOT = {'./usr/tool': FILE, './usr/other': FILE, './usr/link': LINK}


def tar(path, entries):
    with tarfile.open(path, 'w', format=tarfile.PAX_FORMAT) as archive:
        for name, fields in entries.items():
            member = tarfile.TarInfo(name)
            for field, value in fields.items():
                if field != 'data':
                    setattr(member, field, value)
            member.size = len(fields['data'])
            archive.addfile(member, io.BytesIO(fields['data']))


class Compare(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.old, self.new = Path(temp.name) / 'old', Path(temp.name) / 'new'
        self.old.mkdir()
        self.new.mkdir()

    def run_on(self, old, new):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = compare.main([str(old), str(new)])
        return code, out.getvalue().splitlines()

    def roots(self, entries):
        tar(self.old / 'rootfs.tar', ROOT)
        tar(self.new / 'rootfs.tar', entries)
        return self.run_on(self.old / 'rootfs.tar', self.new / 'rootfs.tar')

    def changed(self, name, **fields):
        return self.roots({**ROOT, name: {**ROOT[name], **fields}})

    def test_equal_roots_are_equal(self):
        self.assertEqual(self.roots(ROOT), (0, ['same: 3 root entries']))

    def test_one_byte_is_named(self):
        self.assertEqual(self.changed('./usr/tool', data=b'onf'), (1, ['DIFF usr/tool: sha256']))

    def test_a_mode_is_named(self):
        self.assertEqual(self.changed('./usr/tool', mode=0o4755), (1, ['DIFF usr/tool: mode']))

    def test_an_owner_is_named(self):
        self.assertEqual(self.changed('./usr/tool', uid=990), (1, ['DIFF usr/tool: uid']))
        self.assertEqual(self.changed('./usr/tool', gid=990), (1, ['DIFF usr/tool: gid']))

    def test_a_link_is_named(self):
        self.assertEqual(self.changed('./usr/link', linkname='other'), (1, ['DIFF usr/link: link']))

    def test_an_xattr_is_named(self):
        self.assertEqual(self.changed('./usr/tool', pax_headers={XATTR: 'x'}),
                         (1, ['DIFF usr/tool: xattrs']))

    def test_a_time_is_named(self):
        self.assertEqual(self.changed('./usr/tool', mtime=1001), (1, ['DIFF usr/tool: mtime']))

    def test_a_missing_entry_is_named_on_both_sides(self):
        fewer = {name: fields for name, fields in ROOT.items() if name != './usr/other'}
        self.assertEqual(self.roots(fewer), (1, ['GONE usr/other']))
        old, new = self.old / 'rootfs.tar', self.new / 'rootfs.tar'
        self.assertEqual(self.run_on(new, old), (1, ['ADDED usr/other']))

    def test_the_same_entries_in_another_order_are_not_the_same_bytes(self):
        self.assertEqual(self.roots(dict(reversed(ROOT.items()))),
                         (1, ['DIFF rootfs.tar: sha256, but every entry is the same']))

    def test_folders_are_compared_by_bytes_and_a_root_by_entries(self):
        for folder in (self.old, self.new):
            (folder / 'metadata').mkdir()
            (folder / 'BOOTIMG.img').write_bytes(b'boot')
            (folder / 'metadata/layout.json').write_bytes(b'{}')
            tar(folder / 'rootfs.tar', ROOT)
        self.assertEqual(self.run_on(self.old, self.new), (0, ['same: 3 files']))
        (self.new / 'BOOTIMG.img').write_bytes(b'boos')
        (self.new / 'metadata/layout.json').unlink()
        (self.new / 'extra').write_bytes(b'')
        tar(self.new / 'rootfs.tar', {**ROOT, './usr/tool': {**FILE, 'data': b'two'}})
        self.assertEqual(self.run_on(self.old, self.new), (1, [
            'GONE metadata/layout.json', 'ADDED extra', 'DIFF BOOTIMG.img: sha256',
            'DIFF rootfs.tar: usr/tool: sha256']))

    def test_what_cannot_be_compared_is_an_error_not_a_match(self):
        (self.old / 'image').write_bytes(b'')
        for new in (self.new / 'missing', self.new):
            with self.subTest(new=new), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as stop:
                    compare.main([str(self.old / 'image'), str(new)])
                self.assertEqual(stop.exception.code, 2)
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as stop:
            compare.main([str(self.new), str(self.new)])
        self.assertEqual(stop.exception.code, 2)


if __name__ == '__main__':
    unittest.main()
