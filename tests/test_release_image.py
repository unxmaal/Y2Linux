"""A release made from what tools/image/build.py left: its public package and its legal folder."""
# SPDX-License-Identifier: GPL-2.0-only
import json
import os
from pathlib import Path
import shutil
from unittest import mock
import unittest

from tests.release_fixture import LINUX, REBORN, VERSIONS, ReleaseCase, digest, names, write
from tools.production import privacy, release

LIST = 'root (public)\nno Last.fm or report-upload key (made up)\nno libfreeaptx\n\n- 0644          3 etc/hostname\n'


class FromImage(ReleaseCase):
    def setUp(self):
        super().setUp()
        self.build()
        self.old = self.out / 'release-7/unsigned'
        self.package, self.legal = self.root / 'image/package', self.root / 'image/legal'
        shutil.copytree(self.out / 'release-7/first-install', self.package / 'install')
        install = self.package / 'install'
        write(install / 'metadata/versions.json', json.dumps(VERSIONS))
        self.sums()
        shutil.copytree(self.workspace / 'buildroot/legal-info', self.legal / 'legal-info')
        (self.legal / 'legal-info/THIRD-PARTY-SOURCES.txt').unlink()
        write(self.legal / 'versions.json', json.dumps(VERSIONS))
        write(self.legal / 'installed-arm-tools.json', json.dumps({'versions': VERSIONS, 'passed': True}))
        write(self.legal / 'arm-library-1000.json', '{}')
        write(self.legal / 'checks/root', LIST + 'passed\n')
        self.steps.clear()
        self.heads = {'Y2Linux': LINUX, 'Y2Reborn': REBORN}

    def sums(self):
        install = self.package / 'install'
        write(install / 'SHA256SUMS', ''.join(f'{digest(install / name)}  {name}\n' for name in names(install)
                                              if name != 'SHA256SUMS'))

    def make(self, label='8'):
        def git(repo, *args):
            return self.heads[repo.name] if args[:2] == ('rev-parse', 'HEAD') else ''
        self.unsigned = self.out / f'release-{label}/unsigned'
        with mock.patch.object(release, 'git', git), mock.patch.object(release, 'contract_difference', lambda: None), \
                mock.patch.object(release.Steps, 'run', lambda *a, **k: self.step(*a, **k)), \
                mock.patch.object(release, 'firmware_free', lambda images, _: {p.name: False for p in images}), \
                self.alone():
            return self.run_main('build', '--label', label, '--stock', self.stock, '--from-image', self.package,
                                 '--legal', self.legal, '--no-prune')

    def refused(self, *words):
        with self.assertRaises(SystemExit) as stopped:
            self.make()
        for word in words:
            self.assertIn(word, str(stopped.exception))
        self.assertFalse(self.unsigned.exists())

    def test_the_same_assets_as_the_old_way_of_the_same_files(self):
        # The old way's package of the same build, packed again with the files both have.
        first = self.package / 'install'
        release.source_assets(self.root / 'old/assets', first, self.workspace / 'buildroot/legal-info', VERSIONS)
        before = {name: digest(self.root / 'image' / name) for name in names(self.root / 'image')}
        said = self.make()
        self.assertEqual(names(self.unsigned / 'assets'), names(self.old / 'assets'))
        for name in names(self.root / 'old/assets'):
            self.assertEqual(digest(self.unsigned / 'assets' / name), digest(self.root / 'old/assets' / name), name)
        self.assertEqual(names(self.unsigned / 'update'), names(self.old / 'update'))
        for name in names(self.old / 'update'):
            if name != 'SHA256SUMS':
                self.assertEqual(digest(self.unsigned / 'update' / name), digest(self.old / 'update' / name), name)
        self.assertEqual({name: digest(self.root / 'image' / name) for name in names(self.root / 'image')}, before)
        self.assertIn(digest(self.unsigned / 'SHA256SUMS'), said)

    def test_it_builds_nothing_and_checks_the_package_for_what_is_private(self):
        self.make()
        self.assertEqual([Path(argv[1]).name for argv in self.steps if argv[0] == 'python3'],
                         ['privacy.py', 'privacy.py'])
        self.assertEqual(len(self.steps), 2)

    def test_the_real_privacy_check_accepts_what_is_signed(self):
        # It refuses any Y2DATA.img: the update has none, the first-install package does.
        checked, step = [], self.step

        def run(steps, name, argv, **more):
            if '--tree' in argv:
                folder = Path(argv[argv.index('--tree') + 1])
                privacy.tree(folder)
                checked.extend(names(folder))
            return step(steps, name, argv, **more)
        with mock.patch.object(self, 'step', run):
            self.make()
        self.assertEqual(checked, [name for name in names(self.unsigned / 'update') if name != 'SHA256SUMS'])

    def test_it_can_be_signed(self):
        self.make()
        self.assertEqual((self.unsigned / 'root-contents.txt').read_text(), LIST)
        facts = json.loads((self.unsigned / 'build.json').read_text())
        self.assertEqual((facts['label'], facts['linux_commit'], facts['reborn_commit']), ('8', LINUX, REBORN))
        self.assertIn('installed-arm-tools.json', names(self.out / 'release-8/receipts'))
        self.sign(label='8')
        self.assertIn('manifest.sig', names(self.out / 'release-8/assets'))

    def test_an_image_of_another_commit_than_the_checkouts_is_refused(self):
        for repo, commit in (('Y2Linux', LINUX), ('Y2Reborn', REBORN)):
            self.heads[repo] = 'c' * 40
            self.refused(repo, commit)
            self.heads[repo] = commit

    def test_a_legal_folder_of_another_build_is_refused(self):
        other = {**VERSIONS, 'reborn_source_commit': 'c' * 40}
        write(self.legal / 'versions.json', json.dumps(other))
        self.refused(str(self.legal))
        write(self.legal / 'versions.json', json.dumps(VERSIONS))
        for receipt in ({'versions': other, 'passed': True}, {'versions': VERSIONS, 'passed': False}):
            write(self.legal / 'installed-arm-tools.json', json.dumps(receipt))
            self.refused('installed-arm-tools.json')

    def test_a_root_that_did_not_pass_as_public_is_refused(self):
        for text in (LIST, LIST.replace('(public)', '(private)') + 'passed\n', '', 'passed\n'):
            write(self.legal / 'checks/root', text)
            with self.subTest(text[-20:]):
                self.refused('checks/root')
        (self.legal / 'checks/root').unlink()
        self.refused('checks/root')

    def test_a_package_that_is_not_what_was_packed_is_refused(self):
        write(self.package / 'install/Y2DATA.img', 'other')
        self.refused('Y2DATA.img')
        self.sums()
        write(self.package / 'install/more.txt', 'x')
        self.refused('more.txt')

    def test_the_options_belong_together(self):
        for more in (['--from-image', self.package], ['--legal', self.legal],
                     ['--from-image', self.package, '--legal', self.legal, '--clean']):
            with self.subTest(more), mock.patch('sys.stderr'), self.assertRaises(SystemExit):
                self.run_main('build', '--label', '8', '--stock', self.stock, *more)
        self.assertFalse((self.out / 'release-8').exists())

    def test_a_key_in_the_environment_is_refused(self):
        with mock.patch.dict(os.environ, {'Y2_REPORT_UPLOAD_KEY': 'MADE-UP'}):
            self.refused('Y2_REPORT_UPLOAD_KEY')


if __name__ == '__main__':
    unittest.main()
