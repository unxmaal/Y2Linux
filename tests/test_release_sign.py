"""A release is built without a key and signed by a second command, on any computer."""
# SPDX-License-Identifier: GPL-2.0-only
import json
import os
import shutil
from unittest import mock
import unittest

from tests.release_fixture import KEY_ID, LINUX, REBORN, ReleaseCase, digest, names, write
from tools.production import release
from tools.update import package

INDEX = {'schema': package.INDEX_SCHEMA, 'product': 'Y2', 'key_id': 'k', 'serial': 5,
         'latest': {'tag': 'baseline-6', 'release_version': '1', 'sequence': 600, 'manifest_sha256': '0' * 64},
         'withdrawn': [{'sequence': 500, 'release_version': '0', 'reason': 'bad'}]}


class Build(ReleaseCase):
    def test_it_ends_with_what_is_to_be_signed_and_its_sums(self):
        said = self.build()
        self.assertEqual(names(self.unsigned / 'update'), [
            'BOOTIMG.img', 'SHA256SUMS', 'Y2ROOT.img', 'metadata/versions.json', 'recovery-install/RECOVERY.img'])
        listed = dict(reversed(line.split('  ', 1))
                      for line in (self.unsigned / 'SHA256SUMS').read_text().splitlines())
        self.assertEqual(sorted([*listed, 'SHA256SUMS']), names(self.unsigned))
        for name, value in listed.items():
            self.assertEqual(digest(self.unsigned / name), value)
        self.assertIn(digest(self.unsigned / 'SHA256SUMS'), said)
        facts = json.loads((self.unsigned / 'build.json').read_text())
        self.assertEqual((facts['label'], facts['linux_commit'], facts['reborn_commit'], facts['update_sequence'],
                          facts['production_tests']), ('7', LINUX, REBORN, 700, 3))
        self.assertFalse(list(self.out.rglob('*.sig')))
        self.assertFalse((self.out / 'release-7/assets').exists())

    def test_it_takes_no_key(self):
        for option in ('--key', '--key-id', '--private'):
            with self.subTest(option), mock.patch('sys.stderr'), self.assertRaises(SystemExit):
                self.build(option, self.key)
        self.assertEqual(self.steps, [])
        with mock.patch.object(package, 'sign', side_effect=AssertionError('signed')):
            self.build()
        self.assertFalse([argv for argv in self.steps if '--private' in argv or str(self.key) in argv])

    def test_a_forbidden_file_or_key_ends_it(self):
        for name in ('usr/share/reborn/lastfm-api.json', 'usr/share/y2linux/report-upload.json',
                     'usr/lib/libfreeaptx.so.0', 'lib/firmware/WMT_SOC.cfg'):
            with self.subTest(name), self.assertRaises(SystemExit) as stopped:
                self.more_in_root = {name: 'MADE-UP-VALUE'}
                self.build()
            self.assertIn(name, str(stopped.exception))
            self.assertNotIn('MADE-UP', str(stopped.exception))
            self.assertFalse((self.out / 'release-7/unsigned').exists())

    def test_a_key_in_the_environment_is_refused_before_the_build(self):
        for name in ('Y2_LASTFM_API_KEY', 'Y2_LASTFM_SHARED_SECRET', 'Y2_REPORT_UPLOAD_KEY'):
            with self.subTest(name), mock.patch.dict(os.environ, {name: 'MADE-UP-VALUE'}), \
                    self.assertRaisesRegex(SystemExit, name) as stopped:
                self.build()
            self.assertNotIn('MADE-UP', str(stopped.exception))
        self.assertEqual(self.steps, [])

    def test_the_contents_of_the_root_are_beside_what_is_signed_and_in_no_asset(self):
        self.build()
        said = (self.unsigned / 'root-contents.txt').read_text()
        self.assertIn('no libfreeaptx', said)
        self.assertIn(' etc/hostname\n', said)
        self.sign()
        self.assertNotIn('root-contents.txt', names(self.out / 'release-7/assets'))

    def test_without_zip_nothing_is_built(self):
        with mock.patch.object(ReleaseCase, 'step', side_effect=AssertionError('built')), \
                mock.patch.object(release, 'git', lambda *_: ''), \
                mock.patch.object(release, 'contract_difference', lambda: None), \
                mock.patch.object(shutil, 'which', lambda _: None), \
                self.assertRaisesRegex(SystemExit, 'zip'):
            self.run_main('build', '--label', '7', '--stock', self.stock)
        self.assertFalse((self.out / 'release-7').exists())


class Sign(ReleaseCase):
    def setUp(self):
        super().setUp()
        self.build()
        self.assets = self.out / 'release-7/assets'

    def refused(self, words, *more, **how):
        with mock.patch.object(package, 'sign', side_effect=AssertionError('signed')), \
                self.assertRaises(SystemExit) as stopped:
            self.sign(*more, **how)
        for word in words:
            self.assertIn(word, str(stopped.exception))
        self.assertFalse(self.assets.exists())

    def test_it_makes_the_assets_and_the_index(self):
        self.sign('--notes', 'Hello')
        self.assertEqual(names(self.assets), sorted([
            'SHA256SUMS', 'Y2Linux-1.0.0-beta.5-first-install.zip',
            'Y2Linux-1.0.0-beta.5-sources-buildroot-legal-info.tar', 'Y2Linux-sources-toolchain-0123456789ab.tar',
            next(name for name in names(self.assets) if name.startswith('Y2Linux-sources-third-party-')),
            'bootimg.img.gz', 'linux-6.18.56.tar.xz', 'manifest.json', 'manifest.sig', 'recovery.img.gz',
            'releases.json', 'releases.sig', 'rootfs.ext4.gz']))
        manifest = json.loads((self.assets / 'manifest.json').read_text())
        self.assertEqual((manifest['key_id'], manifest['notes'], manifest['sequence']), (KEY_ID, 'Hello', 700))
        index = json.loads((self.assets / 'releases.json').read_text())
        self.assertEqual(index['latest'], package.index_entry('baseline-7', (self.assets / 'manifest.json').read_bytes()))
        summary = json.loads((self.out / 'release-7/summary.json').read_text())
        self.assertEqual(summary['assets']['manifest.sig'], 64)
        self.assertTrue((self.out / 'release-7/receipts/ota-release.json').exists())

    def test_the_signatures_are_the_keys(self):
        if self.public is None:
            self.skipTest('no libsodium in this environment')
        self.sign()
        verify = package.sodium().crypto_sign_verify_detached
        import ctypes
        for name in ('manifest', 'releases'):
            raw, signature = (self.assets / f'{name}.json').read_bytes(), (self.assets / f'{name}.sig').read_bytes()
            self.assertEqual(verify(signature, raw, ctypes.c_ulonglong(len(raw)), self.public), 0)
            self.assertNotEqual(verify(signature, raw + b' ', ctypes.c_ulonglong(len(raw) + 1), self.public), 0)

    def test_on_another_computer_it_needs_only_the_folder(self):
        moved = self.root / 'carried'
        shutil.move(self.unsigned, moved)
        shutil.rmtree(self.project)
        self.sign('--input', moved)
        self.assertIn('manifest.sig', names(self.assets))
        self.assertEqual(json.loads((self.out / 'release-7/summary.json').read_text())['reborn_commit'], REBORN)

    def test_a_wrong_sum_stops_it_before_it_signs(self):
        for name in ('update/Y2ROOT.img', 'assets/linux-6.18.56.tar.xz', 'build.json', 'update/SHA256SUMS'):
            with self.subTest(name):
                path = self.unsigned / name
                before = path.read_bytes()
                path.unlink()  # not through a second name of the same file
                path.write_bytes(before[:-1] + b'?')
                self.refused(['wrong sum', name])
                path.write_bytes(before)
        self.sign()

    def test_a_missing_file_stops_it_before_it_signs(self):
        (self.unsigned / 'assets/linux-6.18.56.tar.xz').unlink()
        self.refused(['missing', 'assets/linux-6.18.56.tar.xz'])
        shutil.rmtree(self.unsigned / 'update/recovery-install')
        self.refused(['update/recovery-install/RECOVERY.img'])

    def test_a_file_the_list_does_not_name_stops_it_before_it_signs(self):
        for name in ('assets/extra.tar', '.DS_Store', 'new/folder/file'):
            with self.subTest(name):
                write(self.unsigned / name, 'x')
                self.refused(['not in the list', name])
                (self.unsigned / name).unlink()
        os.symlink(self.root, self.unsigned / 'assets/link')
        self.refused(['not in the list', 'assets/link'])

    def test_a_link_in_place_of_a_file_is_refused(self):
        path = self.unsigned / 'update/BOOTIMG.img'
        shutil.move(path, self.root / 'elsewhere')
        os.symlink(self.root / 'elsewhere', path)
        self.refused(['not a file', 'update/BOOTIMG.img'])

    def test_a_list_that_is_none_is_refused(self):
        sums = self.unsigned / 'SHA256SUMS'
        good = sums.read_text()
        for text in (good + good.splitlines()[0] + '\n', good + 'x\n', good + '0' * 64 + '  ../outside\n', ''):
            sums.write_text(text)
            self.refused(['SHA256SUMS' if not text.endswith('outside\n') else '../outside'])
        sums.unlink()
        self.refused(['SHA256SUMS'])

    def test_a_folder_of_another_label_is_refused(self):
        self.refused(['7', '8'], '--input', self.unsigned, label='8')

    def test_a_key_that_cannot_sign_leaves_no_assets(self):
        self.key.chmod(0o644)
        if self.public is None:
            self.key.unlink()
        with self.assertRaises((ValueError, OSError)):
            self.sign()
        self.assertFalse(self.assets.exists())

    def test_it_can_be_started_again_after_a_failure_but_not_after_a_success(self):
        with mock.patch.object(package, 'release_index', side_effect=OSError('full')), self.assertRaises(OSError):
            self.sign()
        self.assertFalse(self.assets.exists())
        self.sign()
        before = digest(self.assets / 'manifest.sig')
        with self.assertRaisesRegex(SystemExit, 'signed already'):
            self.sign()
        self.assertEqual(digest(self.assets / 'manifest.sig'), before)

    def test_the_index_goes_on_from_the_one_that_is_served(self):
        with mock.patch('sys.stderr'), self.assertRaises(SystemExit):
            self.sign(index=())  # neither the served one nor the word that there is none
        served = self.root / 'releases.json'
        for bad in ('no json', '{}', json.dumps({**INDEX, 'schema': 'other'}), json.dumps({**INDEX, 'serial': '5'})):
            served.write_text(bad)
            self.refused(['releases.json'], index=('--previous-index', served))
        served.write_text(json.dumps({**INDEX, 'serial': 1 << 40}))
        self.sign(index=('--previous-index', served))
        index = json.loads((self.assets / 'releases.json').read_text())
        self.assertEqual((index['serial'], index['withdrawn']), ((1 << 40) + 1, INDEX['withdrawn']))

    def test_an_old_python_is_named(self):
        with mock.patch.object(release.sys, 'version_info', (3, 9, 6)):
            self.refused(['3.11'])


class Publish(ReleaseCase):
    """publish sends what was signed; it signs nothing."""

    def setUp(self):
        super().setUp()
        self.build()
        self.release = self.out / 'release-7'

    def check(self, previous):
        release.check_index(self.release, 'baseline-7', previous)

    def test_an_unsigned_release_is_refused(self):
        with self.assertRaisesRegex(SystemExit, 'release.py sign'):
            self.check(None)

    def test_the_index_must_follow_the_served_one(self):
        served = self.root / 'releases.json'
        served.write_text(json.dumps(INDEX))
        self.sign(index=('--previous-index', served))
        self.check(INDEX)
        for changed in ({'serial': 1 << 40}, {'withdrawn': []}):
            with self.subTest(changed), self.assertRaisesRegex(SystemExit, 'sign again'):
                self.check({**INDEX, **changed})
        with self.assertRaisesRegex(SystemExit, 'sign again'):
            self.check(None)
        with self.assertRaisesRegex(SystemExit, 'baseline-8'):
            release.check_index(self.release, 'baseline-8', INDEX)
        (self.release / 'assets/manifest.json').write_text('{"release_version": "1", "sequence": 1}')
        with self.assertRaisesRegex(SystemExit, 'manifest'):
            self.check(INDEX)


class Library(unittest.TestCase):
    def test_libsodium_is_found_where_a_mac_has_it(self):
        with mock.patch.object(package.ctypes.util, 'find_library', lambda _: None), \
                mock.patch.object(package.sys, 'platform', 'darwin'), \
                mock.patch.object(package.os.path, 'exists', lambda path: path.startswith('/opt/homebrew')):
            self.assertEqual(package.sodium_name(), '/opt/homebrew/lib/libsodium.dylib')
        with mock.patch.object(package.ctypes.util, 'find_library', lambda _: None), \
                mock.patch.object(package.os.path, 'exists', lambda _: False), \
                self.assertRaisesRegex(RuntimeError, 'libsodium'):
            package.sodium_name()


if __name__ == '__main__':
    unittest.main()
