"""Owner keys reach the build only as secrets, in their own stage; all values here are made up."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from tools.image import build

HELPER = Path(__file__).resolve().parents[1] / 'tools/image/helpers/keys.py'
LASTFM = {'api_key': 'deadbeef' * 4, 'shared_secret': 'feedc0de' * 4}
REPORT = {'upload_key': 'MADE-UP-upload-key-0000000000000000'}
VALUES = [*LASTFM.values(), *REPORT.values()]


def key_file(folder, name, value, mode=0o600):
    path = Path(folder) / name
    path.write_text(json.dumps(value))
    path.chmod(mode)
    return path


class Folder(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)


class Arguments(Folder):
    def test_a_build_without_keys_has_no_secret_and_no_label(self):
        self.assertEqual(build.key_arguments(None, None, None), ({}, []))

    def test_keys_go_in_as_secret_files_with_the_chosen_label(self):
        lastfm = key_file(self.folder, 'a', LASTFM)
        report = key_file(self.folder, 'b', REPORT)
        args, flags = build.key_arguments(lastfm, report, 'try-1')
        self.assertEqual(args, {'KEYS_LABEL': 'try-1'})
        self.assertEqual(flags, ['--secret', f'id=lastfm,src={lastfm}',
                                 '--secret', f'id=report,src={report}'])
        for value in VALUES:
            self.assertNotIn(value, ' '.join(flags) + str(args))

    def test_the_key_files_are_never_opened(self):
        lastfm = key_file(self.folder, 'a', LASTFM)
        with mock.patch('builtins.open', side_effect=AssertionError('opened')), \
                mock.patch.object(Path, 'open', side_effect=AssertionError('opened')), \
                mock.patch.object(Path, 'read_bytes', side_effect=AssertionError('read')), \
                mock.patch.object(Path, 'read_text', side_effect=AssertionError('read')):
            build.key_arguments(lastfm, None, 'x')

    def test_a_key_without_a_label_is_refused(self):
        lastfm = key_file(self.folder, 'a', LASTFM)
        with self.assertRaisesRegex(SystemExit, 'label'):
            build.key_arguments(lastfm, None, None)

    def test_a_label_without_a_key_is_refused(self):
        with self.assertRaisesRegex(SystemExit, 'label'):
            build.key_arguments(None, None, 'x')

    def test_a_key_others_can_read_is_refused(self):
        lastfm = key_file(self.folder, 'a', LASTFM, 0o640)
        with self.assertRaisesRegex(SystemExit, '600'):
            build.key_arguments(lastfm, None, 'x')

    def test_a_missing_key_file_is_refused(self):
        with self.assertRaisesRegex(SystemExit, 'no such'):
            build.key_arguments(None, self.folder / 'gone', 'x')


class Helper(Folder):
    """helpers/keys.py, run inside the key stage on the mounted secrets."""

    def install(self, lastfm, report):
        spec = importlib.util.spec_from_file_location('y2_keys', HELPER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        out = self.folder / 'out'
        out.mkdir()
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            module.install(out, lastfm, report)
        return out, printed.getvalue()

    def test_both_keys_are_written_for_their_owner_only_and_not_printed(self):
        out, printed = self.install(key_file(self.folder, 'a', LASTFM, 0o400),
                                    key_file(self.folder, 'b', REPORT, 0o400))
        for name, value in (('lastfm-api.json', LASTFM), ('report-upload.json', REPORT)):
            self.assertEqual(json.loads((out / name).read_text()), value)
            self.assertEqual((out / name).stat().st_mode & 0o777, 0o600)
        for value in VALUES:
            self.assertNotIn(value, printed)

    def test_an_absent_secret_never_becomes_the_owners_own_file(self):
        home = self.folder / 'home'
        (home / '.local/share/y2linux').mkdir(parents=True)
        key_file(home / '.local/share/y2linux', 'lastfm-api.json', LASTFM)
        with mock.patch.dict(os.environ, {'HOME': str(home)}):
            out, _ = self.install(self.folder / 'gone', self.folder / 'gone2')
        self.assertEqual(list(out.iterdir()), [])


class Command(Folder):
    """build.py with keys: nothing that could share the key stage's layer."""

    def test_a_cache_export_is_refused_with_keys(self):
        lastfm = key_file(self.folder, 'a', LASTFM)
        with mock.patch.object(build.subprocess, 'Popen') as started, \
                self.assertRaisesRegex(SystemExit, 'cache'):
            build.main(['--linux', '.', '--reborn', '.', '--contexts', str(self.folder / 'c'),
                        '--out', str(self.folder / 'o'), '--min-free-gb', '0',
                        '--lastfm-key', str(lastfm), '--keys-label', 'x',
                        '--', '--cache-to', 'type=local,dest=/x'])
        started.assert_not_called()


class PackageArguments(Folder):
    def main(self, *more):
        with mock.patch.object(build.subprocess, 'Popen') as started:
            try:
                build.main(['--linux', '.', '--reborn', '.', '--contexts',
                            str(self.folder / 'c'), '--out', str(self.folder / 'o'),
                            '--min-free-gb', '0', *more])
            finally:
                started.assert_not_called()

    def test_packaging_without_the_stock_firmware_starts_nothing(self):
        with self.assertRaisesRegex(SystemExit, 'stock'):
            self.main('--package', str(self.folder / 'p'))

    def test_a_private_package_without_a_public_key_starts_nothing(self):
        with self.assertRaisesRegex(SystemExit, 'pub'):
            self.main('--package', str(self.folder / 'p'), '--stock', str(self.folder))
