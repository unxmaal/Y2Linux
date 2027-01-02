"""umtprd patch 0005: music object formats and Reborn library tags.

Builds the pinned responder with every Y2 patch, then drives the real dataset
builders against a temporary library shaped like Reborn's (WAL, written by
another connection while umtprd reads it)."""
import hashlib
import os
import shutil
import sqlite3
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ARCHIVE = ROOT/'.cache/buildroot-dl/y2-mtp/y2-mtp-c79faa212108cce4909ab28dfafe6abca82d2d1c.tar.gz'
SCHEMA = '''
CREATE TABLE sources(id TEXT PRIMARY KEY, root TEXT NOT NULL, online INTEGER NOT NULL);
CREATE TABLE tracks(id INTEGER PRIMARY KEY, source_id TEXT NOT NULL REFERENCES sources(id), path TEXT NOT NULL,
  filename TEXT NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL,
  album TEXT NOT NULL, album_artist TEXT NOT NULL, track INTEGER NOT NULL, disc INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL, codec TEXT NOT NULL, sample_rate INTEGER NOT NULL, channels INTEGER NOT NULL,
  bitrate INTEGER NOT NULL, artwork INTEGER NOT NULL, seen INTEGER NOT NULL, deleted INTEGER NOT NULL DEFAULT 0,
  genre TEXT NOT NULL DEFAULT '', UNIQUE(source_id,path));
'''
FILES = ('song.mp3', 'OLD.FLAC', 'both.m4a', 'gone.ogg', 'untitled.opus', 'voice.oga', 'take.wav', 'old.wma',
         'raw.aac', 'notes.txt', 'noext', 'cover.mp3.jpg')


def library(path, media):
    db = sqlite3.connect(path, isolation_level=None)
    db.execute('PRAGMA journal_mode=WAL')
    db.executescript(SCHEMA)
    db.executemany('INSERT INTO sources VALUES (?,?,?)', [('sd-old', str(media), 0), ('sd-new', str(media), 1)])

    def track(source, name, title, artist='', deleted=0, **tags):
        values = dict(album='', album_artist='', track=0, disc=0, duration_ms=0, sample_rate=0, channels=0,
                      bitrate=0, genre='')
        values.update(tags)
        db.execute('INSERT INTO tracks(source_id,path,filename,size,mtime,title,artist,album,album_artist,track,disc,'
                   'duration_ms,codec,sample_rate,channels,bitrate,artwork,seen,deleted,genre) '
                   'VALUES (?,?,?,1,1,?,?,?,?,?,?,?,"",?,?,?,0,1,?,?)',
                   (source, '%s/Music/%s' % (media, name), name, title, artist, values['album'],
                    values['album_artist'], values['track'], values['disc'], values['duration_ms'],
                    values['sample_rate'], values['channels'], values['bitrate'], deleted, values['genre']))
    track('sd-new', 'song.mp3', 'Real Title é', 'Artist A', album='Album A', album_artist='Album Artist',
          track=7, disc=1, duration_ms=245000, sample_rate=44100, channels=2, bitrate=320000, genre='Jazz')
    track('sd-old', 'song.mp3', 'Stale Song', 'Old Artist')
    track('sd-old', 'OLD.FLAC', 'Stale', 'Old Artist')
    track('sd-old', 'both.m4a', 'Stale Both')
    track('sd-new', 'both.m4a', 'Fresh Both')
    track('sd-new', 'gone.ogg', 'Deleted', deleted=1)
    track('sd-new', 'untitled.opus', '', 'Someone')
    return db


@unittest.skipUnless(shutil.which('cc') and shutil.which('make') and Path('/usr/include/sqlite3.h').exists(),
                     'cc, make and SQLite headers required')
class MusicTags(unittest.TestCase):
    def responder(self, base, test):
        """The responder with every Y2 patch, linked into the test program."""
        with tarfile.open(ARCHIVE) as source:
            source.extractall(base, filter='data')
        source = next(base.glob('uMTP-Responder-*'))
        for patchfile in sorted((ROOT/'buildroot/package/y2-mtp').glob('*.patch')):
            subprocess.run(['patch', '--batch', '--fuzz=0', '-p1', '-i', str(patchfile)], cwd=source, check=True,
                           stdout=subprocess.DEVNULL)
        for name in ('h', 'c'):
            shutil.copyfile(ROOT/('tools/usb/mtp-safe.'+name),
                            source/('inc' if name == 'h' else 'src')/('mtp-safe.'+name))
        build = subprocess.run(['make', '-j4'], cwd=source, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True)
        self.assertEqual(build.returncode, 0, build.stdout)
        self.assertNotIn('warning:', build.stdout)
        flags = ['cc', '-I'+str(source/'inc')]
        main = base/'main.o'
        subprocess.run(flags+['-Dmain=umtprd_original_main', '-c', str(source/'src/umtprd.c'), '-o', str(main)],
                       check=True)
        binary = base/Path(test).stem
        objects = [str(o) for o in (source/'obj').glob('*.o') if o.name != 'umtprd.o']
        subprocess.run(flags+['-Wall', '-Wextra', '-Werror', str(ROOT/'tests'/test), str(main),
                              *objects, '-lsqlite3', '-lpthread', '-lrt', '-o', str(binary)], check=True)
        return binary

    def test_formats_and_library_tags(self):
        if not ARCHIVE.is_file():
            self.skipTest('pinned responder archive not prepared')
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            binary = self.responder(base, 'usb_mtp_music_tags.c')
            media = base/'media'
            (media/'Music').mkdir(parents=True)
            for name in FILES:
                (media/'Music'/name).write_bytes(b'x')
            (base/'data').mkdir()
            db_path = base/'data/library.db'
            writer = library(db_path, media)
            locked_path = base/'data/locked.db'
            locked = sqlite3.connect(locked_path, isolation_level=None)
            locked.executescript(SCHEMA)
            locked.execute('BEGIN EXCLUSIVE')
            before = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (base/'data').iterdir()}
            try:
                run = subprocess.run([str(binary), str(media), str(db_path), str(locked_path)],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=20)
                self.assertEqual(run.returncode, 0, run.stdout)
                self.assertIn('music tags ok', run.stdout)
                after = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in (base/'data').iterdir()
                         if not p.name.endswith('-shm')}
                # Read-only: the library, its WAL and the locked library are untouched, nothing new appears.
                self.assertEqual(after, {k: v for k, v in before.items() if not k.endswith('-shm')})
                self.assertEqual(writer.execute('SELECT count(*) FROM tracks').fetchone()[0], 7)
            finally:
                locked.execute('ROLLBACK')
                locked.close()
                writer.close()
            self.assertFalse(list(media.glob('**/.y2-mtp-*')))
            self.only_the_players_own_library(base, binary, media)

    def test_deleted_files_leave_no_entries_behind(self):
        if not ARCHIVE.is_file():
            self.skipTest('pinned responder archive not prepared')
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            binary = self.responder(base, 'usb_mtp_handles.c')
            (base/'media').mkdir()
            run = subprocess.run([str(binary), str(base/'media')], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                 text=True, timeout=120)
            self.assertEqual(run.returncode, 0, run.stdout)
            self.assertIn('handles ok', run.stdout)

    def test_a_library_gets_a_limited_read(self):
        if not ARCHIVE.is_file():
            self.skipTest('pinned responder archive not prepared')
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            binary = self.responder(base, 'usb_mtp_music_tags.c')
            media = base/'media'
            (media/'Music').mkdir(parents=True)
            (media/'Music/song.mp3').write_bytes(b'x')
            self.assertEqual(self.title(binary, media, self.odd(base/'whole.db', media, '')), 'Real Title \u00e9')
            # A view or a trigger of the library is never run.
            view = 'ALTER TABLE tracks RENAME TO kept; CREATE VIEW tracks AS SELECT * FROM kept;'
            self.assertEqual(self.title(binary, media, self.odd(base/'view.db', media, view)), 'song')
            # A search ends after a fixed number of steps, not at the end of the table.
            long = '''CREATE TABLE bare AS SELECT * FROM tracks WHERE path LIKE '%song.mp3'; DROP TABLE tracks;
                CREATE TABLE tracks AS SELECT * FROM bare LIMIT 0;
                INSERT INTO tracks(source_id, path, title, deleted)
                  WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<2000000)
                  SELECT 'sd-new', 'x', 'x', 0 FROM n;
                INSERT INTO tracks SELECT * FROM bare;'''
            self.assertEqual(self.title(binary, media, self.odd(base/'long.db', media, long)), 'song')

    def odd(self, path, media, script):
        db = library(path, media)
        db.executescript(script)
        db.close()
        return path

    def title(self, binary, media, path):
        run = subprocess.run([str(binary), str(media), str(path), '', 'title'],
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=60)
        self.assertEqual(run.returncode, 0, run.stdout)
        return run.stdout.splitlines()[-1]

    def only_the_players_own_library(self, base, binary, media):
        def title(path):
            try:
                run = subprocess.run([str(binary), str(media), str(path), '', 'title'],
                                     stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=5)
            except subprocess.TimeoutExpired:
                return 'held up'
            self.assertEqual(run.returncode, 0, run.stdout)
            return run.stdout.splitlines()[-1]
        (base/'root').mkdir()
        library(base/'root/library.db', media).close()
        self.assertEqual(title(base/'root/library.db'), 'Real Title é')
        (base/'linked').symlink_to(base/'root')
        (base/'player').mkdir()
        path = base/'player/library.db'
        makers = {'link': lambda new: new.symlink_to(base/'root/library.db'),
                  'second name': lambda new: os.link(base/'root/library.db', new),
                  'pipe': os.mkfifo}
        found = {'folder': title(base/'linked/library.db')}
        for kind, make in makers.items():
            make(path)
            found[kind] = title(path)
            path.unlink()
        for suffix in ('-wal', '-shm', '-journal'):
            for kind, make in makers.items():
                library(path, media).close()
                beside = base/('player/library.db'+suffix)
                make(beside)
                found[kind+suffix] = title(path)
                beside.unlink()
                path.unlink()
        self.assertEqual({kind: name for kind, name in found.items() if name != 'song'}, {})


if __name__ == '__main__':
    unittest.main()
