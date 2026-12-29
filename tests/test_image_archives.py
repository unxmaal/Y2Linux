"""The image build stops before its first step when the download folder lacks an archive."""
import gzip
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock

from tools.image import archives
from tools.image.contexts import Refused

MODULES = b'the modules'
# Buildroot as far as it is asked: a package from the net with an extra download and an archive of its
# own making, one built from the tree, and one that is not chosen but has a sum.
MAKEFILE = '''
y2_production_defconfig:
\t@test -d "$(BR2_EXTERNAL)" && mkdir -p $(O) && touch $(O)/.config
show-info:
\t@test -f $(O)/.config && echo "make: a line before" && cat info.json
printvars:
\t@test "$(VARS)" != %_SHA256 || printf '%s\\n' BR2_X_SHA256=y OUR_APP_MODULES_SHA256=@ OTHER_FILE_SHA256=00
\t@test "$(VARS)" = %_SHA256 || printf '%s\\n' OUR_APP_MODULES=$(BR2_DL_DIR)/our-app/mod.tar.gz OTHER_FILE=$(BR2_DL_DIR)/o/f
'''
MIRROR = 'https|urlencode+https://mirror.example'


def digest(data, kind='sha256'):
    return hashlib.new(kind, data).hexdigest()


def package(name, first, *sources, hashes=()):
    return {'name': name, 'dl_dir': name, 'hashes': list(hashes),
            'downloads': [{'source': source, 'uris': [first, MIRROR]} for source in sources]}


class Folder(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.project, self.downloads, self.packages = (
            self.root / name for name in ('proj', 'downloads', 'dl'))
        info = {'our-app': package('our-app', 'https+https://a.example', 'app.tar.gz', 'extra.txt',
                                   hashes=['edited.hash']),
                'player': package('player', 'local+/src', 'player-1.tar.gz'),
                'old': package('old', 'http+http://b.example', 'old.tar', hashes=['old.hash']),
                'toolchain': {'virtual': True}}
        files = {'Makefile': MAKEFILE.replace('=@', '=' + digest(MODULES)),
                 'info.json': json.dumps(info), 'old.hash': f'# from b\nmd5  {digest(b"old", "md5")}  old.tar\n'}
        self.downloads.mkdir()
        archive = self.downloads / 'buildroot-1.tar.xz'
        with tarfile.open(archive, 'w:xz') as tar:
            for name, text in files.items():
                entry = tarfile.TarInfo('buildroot-1/' + name)
                entry.size = len(text)
                tar.addfile(entry, io.BytesIO(text.encode()))
        self.put(self.project / 'buildroot/inputs.lock.json',
                 json.dumps({'version': '1', 'sha256': digest(archive.read_bytes())}).encode())
        # The commit's own edits write the sums; FFmpeg's may not reach for the network.
        edit = f'''def apply(source):
    (source / 'edited.hash').write_text("sha256  {digest(b'app')}  app.tar.gz\\nsha256  {digest(b'more')}  extra.txt\\n")
'''
        self.put(self.project / 'tools/production/modernize_buildroot.py', edit.encode())
        self.put(self.project / 'tools/production/ffmpeg9.py', b'''def ensure_archive(folder):
    raise SystemExit("fetched")
def apply(source, folder):
    ensure_archive(folder)
''')
        for name, data in (('our-app/app.tar.gz', b'app'), ('our-app/extra.txt', b'more'),
                           ('our-app/mod.tar.gz', gzip.compress(MODULES)), ('old/old.tar', b'old')):
            self.put(self.packages / name, data)

    def put(self, path, data):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)

    def check(self):
        with mock.patch('builtins.print') as said:
            archives.check(self.project, self.root, self.downloads, self.packages, self.root)
        return said.call_args[0][0]

    def refusal(self):
        with self.assertRaises(Refused) as refused:
            self.check()
        return str(refused.exception)

    def test_a_folder_with_everything_passes_and_nothing_stays_behind(self):
        self.assertEqual(self.check(), 'archives: all 4 are there')
        self.assertEqual({path.name for path in self.root.iterdir()}, {'proj', 'downloads', 'dl'})

    def test_each_archive_that_is_missing_or_wrong_is_named_with_the_command(self):
        for name in ('our-app/app.tar.gz', 'our-app/extra.txt', 'our-app/mod.tar.gz', 'old/old.tar'):
            path = self.packages / name
            right = path.read_bytes()
            with self.subTest(name):
                path.unlink()
                said = self.refusal()
                self.assertIn(f'1 of 4 archives are not right in {self.packages}', said)
                self.assertIn(f'  {name}: missing\n', said)
                self.assertIn('python3 tools/image/fetch.py', said)
                for wrong in (b'', right[:-3], gzip.compress(b'other')):
                    path.write_bytes(wrong)
                    self.assertIn(f'  {name}: wrong sum\n', self.refusal())
            path.write_bytes(right)

    def test_all_faults_are_named_at_once(self):
        (self.packages / 'our-app/extra.txt').unlink()
        (self.packages / 'old/old.tar').write_bytes(b'new')
        said = self.refusal()
        self.assertIn('2 of 4', said)
        self.assertIn('extra.txt: missing', said)
        self.assertIn('old.tar: wrong sum', said)

    def test_buildroots_own_archive_is_checked_first(self):
        archive = self.downloads / 'buildroot-1.tar.xz'
        archive.write_bytes(b'cut')
        self.assertIn('buildroot-1.tar.xz: wrong sum', self.refusal())
        archive.unlink()
        self.assertIn('buildroot-1.tar.xz: missing', self.refusal())

    def test_a_buildroot_that_does_not_answer_is_no_pass(self):
        (self.project / 'tools/production/modernize_buildroot.py').write_text('raise ValueError("no such line")')
        self.assertIn('no such line', self.refusal())
        with mock.patch.object(archives, 'unpacked'), mock.patch.object(archives, 'asked', return_value=({}, {})):
            self.assertIn('names no archive', self.refusal())
        with mock.patch.dict('os.environ', PATH=''), self.assertRaisesRegex(Refused, 'make: not found'):
            archives.run(['make'])


if __name__ == '__main__':
    unittest.main()
