"""A package names the source it was built from, and credits the project it is based on."""
# SPDX-License-Identifier: GPL-2.0-only
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from tools.production.source_notice import OWN, PUBLIC, address, notice


class SourceNotice(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        # The image's test environment has no git: this one knows the one question.
        git = self.root / 'bin/git'
        git.parent.mkdir()
        git.write_text('#!/bin/sh\n[ "$*" = "remote get-url origin" ] && cat origin\n')
        git.chmod(0o755)
        path = mock.patch.dict('os.environ', PATH=f'{git.parent}:/usr/bin:/bin')
        path.start()
        self.addCleanup(path.stop)

    def checkout(self, name, origin):
        path = self.root / name
        path.mkdir()
        (path / 'origin').write_text(origin + '\n')
        return path

    def test_an_origin_is_named_without_its_login(self):
        for number, (origin, page) in enumerate({
                'git@github.com:someone/Y2Linux.git': 'https://github.com/someone/Y2Linux',
                'ssh://git@github.com/someone/Y2Linux': 'https://github.com/someone/Y2Linux',
                'https://github.com/someone/Y2Linux.git': 'https://github.com/someone/Y2Linux',
                'https://user:secret@github.com/someone/Y2Linux.git': 'https://github.com/someone/Y2Linux',
                'ssh://me@192.168.1.2/home/me/Y2Linux': None,
                '/home/me/Y2Linux': None,
                'https://github.com.example.org/someone/Y2Linux': None,
                '': None}.items()):
            with self.subTest(origin):
                self.assertEqual(address(self.checkout(str(number), origin)), page)

    def test_a_fork_names_itself_and_the_project_it_changed(self):
        linux = self.checkout('Y2Linux', 'git@github.com:someone/Y2Linux.git')
        reborn = self.checkout('Y2Reborn', 'git@github.com:someone/Y2Reborn.git')
        for text, public in ((OWN, False), (PUBLIC, True)):
            with self.subTest(public=public):
                said = notice(text, linux, reborn, public)
                self.assertIn('ource: https://github.com/someone/Y2Linux ', said)
                self.assertIn('a changed version of https://github.com/SchulzCode/Y2Linux and '
                              'https://github.com/SchulzCode/Y2Reborn.', said)
        self.assertIn('https://github.com/someone/Y2Reborn at the baseline tag', said)

    def test_the_project_itself_has_nothing_to_credit(self):
        linux = self.checkout('Y2Linux', 'https://github.com/SchulzCode/Y2Linux.git')
        reborn = self.checkout('Y2Reborn', 'https://github.com/SchulzCode/Y2Reborn.git')
        for text, public in ((OWN, False), (PUBLIC, True)):
            said = notice(text, linux, reborn, public)
            self.assertIn('https://github.com/SchulzCode/Y2Linux', said)
            self.assertNotIn('changed version', said)

    def test_a_public_package_needs_both_pages(self):
        linux = self.checkout('Y2Linux', 'https://github.com/someone/Y2Linux')
        reborn = self.checkout('Y2Reborn', '/home/me/Y2Reborn')
        for other in (reborn, self.root / 'missing'):
            with self.assertRaisesRegex(ValueError, 'names its source'):
                notice(PUBLIC, linux, other, True)
        self.assertIn('someone/Y2Linux', notice(OWN, linux, self.root / 'missing', False))


if __name__ == '__main__':
    unittest.main()
