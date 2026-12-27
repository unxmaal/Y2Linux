"""release.py writes only to the repositories it is told: it knows none, and guesses none."""
# SPDX-License-Identifier: GPL-2.0-only
import contextlib
import io
import json
from pathlib import Path
import socket
import subprocess
import tempfile
import unittest
from unittest import mock
import urllib.request

from tools.production import release

COMMIT = 'c' * 40
REPO, REBORN_REPO = 'somebody/Y2Linux', 'somebody/Y2Reborn'
# Every command that writes to or deletes from GitHub, complete but for the repository.
OUTWARD = {
    'publish': ['publish', '--label', '7', '--title', 'T', '--notes', 'notes.md', '--yes'],
    'withdraw': ['withdraw', '--tag', 'baseline-7', '--reason', 'bad', '--yes'],
    'github-prune': ['github-prune', '--yes'],
    'github-prune, only looking': ['github-prune', '--dry-run'],
}
SIGNER = ['--key', 'made-up.key', '--key-id', 'made-up']
SIGNED = ('publish', 'withdraw')


class Started(BaseException):
    """A program or a connection was started."""


class Target(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        assets = self.root / 'out/release-7/assets'
        assets.mkdir(parents=True)
        (assets / 'manifest.json').write_text(json.dumps({'release_version': '1.0.0', 'sequence': 7}))
        (self.root / 'out/release-7/summary.json').write_text(json.dumps(
            {'linux_commit': COMMIT, 'reborn_commit': COMMIT}))
        (self.root / 'notes.md').write_text('**B**\n\n<!-- github-only -->\nx\n<!-- /github-only -->\n')
        self.started = []

    def start(self, answer):
        """Stand-ins for every way out; answer(argv) is what a program says."""
        def program(argv, *_, **how):
            argv = [str(part) for part in argv]
            self.started.append(argv)
            said = answer(argv)
            if how.get('text'):
                said = said.decode()
            return subprocess.CompletedProcess(argv, 0, said, said[:0])

        def output(argv, *more, **how):
            return program(argv, *more, **how).stdout

        def refuse(*what, **_):
            raise Started(what)
        for patch in (mock.patch.object(subprocess, 'run', program),
                      mock.patch.object(subprocess, 'check_output', output),
                      mock.patch.object(subprocess, 'Popen', refuse),
                      mock.patch.object(socket, 'socket', refuse),
                      mock.patch.object(urllib.request, 'urlopen', refuse),
                      mock.patch.object(release, 'OUT', self.root / 'out')):
            patch.start()
            self.addCleanup(patch.stop)

    def main(self, *argv):
        said = io.StringIO()
        with mock.patch('sys.argv', ['release.py', *argv]), contextlib.redirect_stderr(said), \
                contextlib.redirect_stdout(said):
            try:
                release.main()
            except SystemExit as stopped:
                return stopped.code, said.getvalue() + str(stopped)
        return 0, said.getvalue()

    def nothing_may_start(self):
        def answer(argv):
            raise Started(argv)
        self.start(answer)

    def refused(self, names, *argv):
        try:
            code, said = self.main(*argv)
        except Started as started:
            self.fail(f'started {started.args[0]}')
        self.assertTrue(code)
        for name in names:
            self.assertIn(name, said)

    def test_without_a_repository_nothing_is_started(self):
        self.nothing_may_start()
        for name, argv in OUTWARD.items():
            with self.subTest(name):
                self.refused(['--repo'], *argv)
        self.assertEqual(self.started, [])

    def test_what_is_no_repository_is_refused(self):
        self.nothing_may_start()
        for name, argv in OUTWARD.items():
            for repo in ('', 'Y2Linux', 'a/b/c', 'https://github.com/a/b', '../b', '-a/b', 'a/..'):
                more = SIGNER if argv[0] in SIGNED else []
                if name == 'publish':
                    more = [*more, f'--reborn-repo={REBORN_REPO}']
                with self.subTest(name, repo=repo):
                    self.refused(['--repo'], *argv, *more, f'--repo={repo}')

    def test_publish_is_told_where_reborn_goes(self):
        self.nothing_may_start()
        self.refused(['--reborn-repo'], *OUTWARD['publish'], *SIGNER, '--repo', REPO)

    def test_the_signing_key_and_the_stock_firmware_are_named(self):
        self.nothing_may_start()
        self.refused(['--key', '--key-id'], *OUTWARD['withdraw'], '--repo', REPO)
        with mock.patch.dict('os.environ', {'Y2_STOCK_PACKAGE': str(self.root)}):
            self.refused(['--stock'], 'build', '--label', '8')

    def test_the_tool_holds_no_name_of_a_target(self):
        for name in ('REPO', 'KEY', 'KEY_ID', 'STOCK', 'INDEX_URL', 'DOWNLOAD'):
            self.assertFalse(hasattr(release, name), name)
        self.assertNotIn('SchulzCode', Path(release.__file__).read_text())

    def test_publish_pushes_nowhere_when_origin_is_another_repository(self):
        for linux, reborn in (('upstream/Y2Linux', REBORN_REPO), (REPO, 'upstream/Y2Reborn')):
            with self.subTest(linux=linux, reborn=reborn):
                def answer(argv):
                    if argv[:3] == ['git', 'remote', 'get-url']:
                        return f'https://github.com/{next(origins)}.git\n'.encode()
                    self.assertNotIn(argv[0], ('gh', 'curl'))
                    self.assertNotIn('push', argv)
                    return b''
                origins = iter((linux, reborn))
                self.start(answer)
                self.refused(['upstream/'], *OUTWARD['publish'], *SIGNER, '--repo', REPO,
                             '--reborn-repo', REBORN_REPO)

    def test_every_address_of_a_push_must_be_the_named_repository(self):
        def answer(argv):
            self.assertEqual(argv, ['git', 'remote', 'get-url', '--push', '--all', 'origin'])
            return f'git@github.com:{REPO}.git\nhttps://github.com/upstream/Y2Linux\n'.encode()
        self.start(answer)
        with self.assertRaisesRegex(SystemExit, 'upstream/Y2Linux'):
            release.check_origin(self.root, REPO)

    def test_the_named_repository_is_the_only_one_read_or_changed(self):
        old = {'tag_name': 'baseline-1', 'name': 'B1', 'draft': False, 'body': '', 'assets': [],
               'published_at': '2026-01-01T00:00:00Z'}

        def answer(argv):
            return json.dumps(old).encode() if argv[:2] == ['gh', 'api'] else b''
        self.start(answer)
        self.assertEqual(self.main('github-prune', '--keep', '0', '--yes', '--repo', REPO)[0], 0)
        self.assertEqual(self.started, [
            ['gh', 'api', '--paginate', f'repos/{REPO}/releases', '--jq', '.[]|@json'],
            ['gh', 'release', 'delete', 'baseline-1', '-R', REPO, '--yes']])


if __name__ == '__main__':
    unittest.main()
