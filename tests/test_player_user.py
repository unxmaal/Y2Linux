"""The player's user and groups, in Buildroot's users-table form; the mark that gives it that user;
and what validate.py says of an image with the mark."""
import io
from pathlib import Path
import re
import sys
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from tools.production.validate import validate_rootfs

MARK = 'etc/y2linux/player-user'
OVERLAY = ROOT / 'buildroot/board/y2/production-overlay'
MOGRIX = 990


def users_tables():
    """Every _USERS variable under buildroot/, as rows of fields."""
    tables = {}
    for path in sorted((ROOT/'buildroot').rglob('*.mk')):
        text = path.read_text().replace('\\\n', ' ')
        found = re.findall(r'^[ \t]*define[ \t]+(\w+_USERS)\b[^\n]*\n(.*?)^[ \t]*endef', text, re.M | re.S)
        found += re.findall(r'^[ \t]*(\w+_USERS)[ \t]*[:+?]?=([^\n]*)', text, re.M)
        for name, body in found:
            lines = (line.split('#')[0].split() for line in body.splitlines())
            tables.setdefault(name, []).extend(line for line in lines if line)
    return tables


class PlayerUser(unittest.TestCase):
    def player(self):
        tables = users_tables()
        self.assertIn('REBORN_USERS', tables, 'REBORN_USERS is not defined')
        return tables['REBORN_USERS']

    def test_the_player_has_a_fixed_user_and_groups(self):
        self.assertEqual(sorted(row[:4] + row[7:8] for row in self.player()), [
            ['-', '-', 'input', '992', '-'],
            ['-', '-', 'render', '993', '-'],
            ['reborn', '991', 'reborn', '991', 'input,render,video,audio'],
        ])

    def test_no_number_is_used_twice(self):
        self.player()
        users, groups = {MOGRIX: {'mogrix'}}, {MOGRIX: {'mogrix'}}
        for rows in users_tables().values():
            for user, uid, group, gid, *_ in rows:
                if user != '-' and int(uid) >= 0:
                    users.setdefault(int(uid), set()).add(user)
                if int(gid) >= 0:
                    groups.setdefault(int(gid), set()).add(group)
        for numbers in (users, groups):
            self.assertEqual({number: names for number, names in numbers.items() if len(names) > 1}, {})

    def test_the_user_cannot_log_in(self):
        rows = [row for row in self.player() if row[0] == 'reborn']
        self.assertEqual([row[4:7] for row in rows], [['*', '-', '-']])


class PlayerImage(unittest.TestCase):
    """validate_rootfs on a made-up image, as far as its check of the build's name: that is the first
    thing missing here, so an image that gets there had nothing wrong with its player."""
    PASSED = 'missing rootfs etc/y2linux/build-id'
    BACK = 'remove buildroot/board/y2/production-overlay/etc/y2linux/player-user'
    ELF = b'\x7fELF\x01\x01' + bytes(12) + b'\x28\x00'
    WITHOUT_ROOT = b'reborn-without-root 1'
    KEY = 'usr/share/mogrix/app-key.pub'
    LAUNCHER = 'usr/sbin/mogrix-appd'
    START = 'etc/init.d/S89mogrix-appd'

    def image(self, **changes):
        """{name: (mode, content)}; no content is a folder, a text a link."""
        files = {
            'usr/bin/reborn': (0o755, self.ELF + b'text ' + self.WITHOUT_ROOT + b' text'),
            'usr/bin/rebornctl': (0o755, self.ELF),
            'usr/lib/reborn/libreborn_media.so': (0o755, self.ELF),
            'root/.ssh': (0o777, '/data/ssh/authorized_keys.d'),
            'etc/dropbear': (0o777, '/data/ssh/host-keys'),
            'etc/passwd': (0o644, b'root:x:0:0:root:/root:/bin/sh\nreborn:x:991:991:Reborn player:/:/bin/false\n'),
            'etc/group': (0o644, b'root:x:0:\nvideo:x:28:reborn\naudio:x:29:reborn\nreborn:x:991:\n'
                                 b'input:x:992:reborn\nrender:x:993:reborn\n'),
            'etc/y2linux/layout-version': (0o644, b'1\n'),
            'etc/y2linux/platform-contract': (0o644, b'y2-platform-v1\n'),
            'data': (0o755, None),
            MARK: (0o644, b'991\n'),
        }
        files.update(changes.pop('files', {}))
        self.assertEqual(changes, {})
        return {name: entry for name, entry in files.items() if entry}

    def said(self, **changes):
        """What validate.py refuses the image for."""
        with tempfile.TemporaryDirectory() as scratch:
            images = Path(scratch) / 'buildroot/images'
            images.mkdir(parents=True)
            with tarfile.open(images / 'rootfs.tar', 'w') as tar:
                for name, (mode, content) in self.image(**changes).items():
                    entry = tarfile.TarInfo('./' + name)
                    entry.mode = mode
                    if content is None:
                        entry.type = tarfile.DIRTYPE
                    elif isinstance(content, str):
                        entry.type, entry.linkname = tarfile.SYMTYPE, content
                    else:
                        entry.size = len(content)
                    tar.addfile(entry, io.BytesIO(content) if entry.isfile() else None)
            with self.assertRaises(ValueError) as refusal:
                validate_rootfs(Path(scratch), Path(scratch), {'rootfs_version': '1', 'build_id': 'made-up'})
        return str(refusal.exception)

    def refused(self, *words, **changes):
        """It is, for the player: the sentence has these words, and says how to go back."""
        text = self.said(**changes)
        for word in words + (self.BACK,):
            self.assertIn(word, text)

    def test_the_image_starts_the_player_as_its_own_user(self):
        mark = OVERLAY / MARK
        self.assertTrue(mark.is_file() and not mark.is_symlink(), 'the mark is missing')
        self.assertEqual(mark.read_bytes(), b'991\n')

    APPS = {KEY: (0o644, b'key'), LAUNCHER: (0o755, b'launcher'), START: (0o755, b'#!/bin/sh\n')}

    def test_an_image_with_apps_and_no_launcher_is_refused(self):
        self.assertEqual(self.said(files=self.APPS), self.PASSED)
        linked = {**self.APPS, self.LAUNCHER: (0o777, 'appd'), 'usr/sbin/appd': (0o755, b'launcher')}
        self.assertEqual(self.said(files=linked), self.PASSED)
        for name in (self.LAUNCHER, self.START):
            for wrong in (None, (0o644, b'not executable'), (0o755, None), (0o777, 'nowhere')):
                with self.subTest(name=name, wrong=wrong):
                    self.refused('/' + self.KEY, '/' + name, files={**self.APPS, name: wrong})

    def test_an_image_without_apps_needs_no_launcher(self):
        self.assertEqual(self.said(), self.PASSED)
        # Only the key makes the difference.
        self.refused('/' + self.LAUNCHER, files={self.KEY: (0o644, b'key')})

    def test_with_a_root_player_no_launcher_is_needed(self):
        key = {self.KEY: (0o644, b'key')}
        self.assertEqual(self.said(files={**key, MARK: None}), self.PASSED)
        self.refused('/' + self.LAUNCHER, files=key)
        # Only that the name is there counts, as when the player starts.
        self.refused('/' + self.LAUNCHER, files={**key, MARK: (0o777, 'nowhere')})

    def test_a_player_that_cannot_give_up_root_is_refused(self):
        for text in (b'', b'reborn-without-root', b'reborn-without-root 2', b'reborn without root 1'):
            with self.subTest(text=text):
                self.refused('/usr/bin/reborn', 'reborn-without-root 1',
                             files={'usr/bin/reborn': (0o755, self.ELF + text)})

    def test_the_text_is_found_wherever_it_lies(self):
        def player(at, text=self.WITHOUT_ROOT):
            return {'usr/bin/reborn': (0o755, (self.ELF.ljust(at, b'r') + text).ljust(3 << 20, b'r'))}
        # Whatever the size of a piece, the text lies across the end of one.
        for size in (1 << n for n in range(12, 22)):
            for before in (1, 10, len(self.WITHOUT_ROOT) - 1):
                with self.subTest(size=size, before=before):
                    self.assertEqual(self.said(files=player(size - before)), self.PASSED)
        end = (3 << 20) - len(self.WITHOUT_ROOT)
        self.assertEqual(self.said(files=player(end)), self.PASSED)
        self.refused('/usr/bin/reborn', files=player(end, self.WITHOUT_ROOT[:-1]))

    def test_an_image_without_the_players_user_is_refused(self):
        whole = self.image()
        passwd, group = whole['etc/passwd'][1], whole['etc/group'][1]
        for wrong in (b'root:x:0:0:root:/root:/bin/sh\n', passwd.replace(b'991:991', b'991:990'),
                      passwd.replace(b'991:991', b'1991:991'), b'x:991\n'):
            with self.subTest(passwd=wrong):
                self.refused('/etc/passwd', '991', files={'etc/passwd': (0o644, wrong)})
        for number in (b'28', b'29', b'991', b'992', b'993'):
            with self.subTest(group=number):
                wrong = group.replace(b':%s:' % number, b':1%s:' % number)
                self.refused('/etc/group', number.decode(), files={'etc/group': (0o644, wrong)})

    def test_the_player_can_pass_through_data(self):
        for data in (None, (0o755, None), (0o711, None)):
            self.assertEqual(self.said(files={'data': data}), self.PASSED)
        # Root's folder, so only what everybody may counts.
        for data in ((0o700, None), (0o750, None), (0o754, None), (0o755, b'a file'), (0o777, 'nowhere')):
            with self.subTest(data=data):
                self.refused('/data', '755', files={'data': data})

    def test_without_the_mark_nothing_is_new(self):
        root = {MARK: None}
        for change in ({}, self.APPS, {self.KEY: (0o644, b'key')}, {'usr/bin/reborn': (0o755, self.ELF)},
                       {'etc/passwd': (0o644, b'')}, {'etc/group': (0o644, b'')}, {'etc/group': None},
                       {'data': (0o700, None)}, {'data': None}):
            with self.subTest(change=change):
                self.assertEqual(self.said(files={**change, **root}), self.PASSED)
        self.assertEqual(self.said(files={**root, 'etc/passwd': None}), 'missing rootfs etc/passwd')
        self.assertEqual(self.said(files={**root, 'usr/bin/reborn': None}), 'missing rootfs usr/bin/reborn')
        # And with it the image is looked at.
        self.refused('/etc/passwd', files={'etc/passwd': (0o644, b'')})


if __name__ == '__main__':
    unittest.main()
