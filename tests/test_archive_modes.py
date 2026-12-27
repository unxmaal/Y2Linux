"""A release's archives do not depend on the umask their files were made under."""
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
import zipfile

from tools.production import release

EPOCH = 1700000000


class Modes(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def folder(self, umask):
        """The same files made under `umask`, below a name that is the same too."""
        old = os.umask(umask)
        try:
            top = self.root / f'{umask:03o}/files'
            (top / 'a').mkdir(parents=True)
            (top / 'a/text').write_text('text')
            os.link(top / 'a/text', top / 'same')
            os.close(os.open(top / 'a/tool', os.O_CREAT | os.O_WRONLY, 0o777))
        finally:
            os.umask(old)
        return top

    def archives(self, make, name):
        found = []
        for umask in (0o022, 0o002, 0o077):
            top = self.folder(umask)
            make(top.parent / name, top)
            found.append(top.parent / name)
        self.assertEqual(len({path.read_bytes() for path in found}), 1)
        return found[1]

    def test_the_tar(self):
        made = self.archives(lambda out, top: release.deterministic_tar(out, top, ['a', 'same'], EPOCH), 't.tar')
        with tarfile.open(made) as archive:
            self.assertEqual({m.name: oct(m.mode) for m in archive},
                             {'files/a': '0o755', 'files/a/text': '0o644', 'files/a/tool': '0o755',
                              'files/same': '0o644'})

    def test_the_zip(self):
        made = self.archives(lambda out, top: release.pack_zip(out, top, 'p', EPOCH), 't.zip')
        with zipfile.ZipFile(made) as archive:
            self.assertEqual({i.filename: oct(i.external_attr >> 16) for i in archive.infolist()},
                             {'p/': '0o40755', 'p/a/': '0o40755', 'p/a/text': '0o100644', 'p/a/tool': '0o100755',
                              'p/same': '0o100644'})


if __name__ == '__main__':
    unittest.main()
