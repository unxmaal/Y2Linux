"""The image build's `legal` target: the licence folder and the checks of the public root's programs."""
# SPDX-License-Identifier: GPL-2.0-only
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

from tests.test_image_dockerfile import IMAGE, instructions, stages, text_of
from tools.image import build

PROJECT = IMAGE.parents[1]
STEPS = ('Configuring', 'Building', 'Installing to target', 'Installing to staging directory',
         'Installing to host directory', 'Installing to images directory')
MAKE = '''#!/bin/sh
# Stands for Buildroot: unpacks what has no .stamp_patched and says what it did.
[ ! -e "$TRIAL/fails" ] || exit 2
for dir in $OUT/buildroot/build/*; do
    [ -e "$dir/.stamp_patched" ] || { touch "$dir/LICENSE" "$dir/.stamp_patched"; printf '\\033[7m>>> %s  Patching\\033[27m\\n' "${dir##*/}"; }
done
cat "$TRIAL/more" 2>/dev/null
mkdir -p $OUT/buildroot/legal-info
echo "$*" > $OUT/buildroot/legal-info/argv
'''


class Script(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.out = self.root / 'out'
        (self.out / 'logs').mkdir(parents=True)
        (self.root / 'bin').mkdir()
        (self.root / 'bin/make').write_text(MAKE)
        (self.root / 'bin/make').chmod(0o755)
        for name, files in (('y2-mtp-1', ()), ('reborn-2', ()), ('zlib-3', ('LICENSE',)),
                            ('y2-codec-experiments-1', ('contract.c',))):
            folder = self.out / 'buildroot/build' / name
            folder.mkdir(parents=True)
            for stamp in ('downloaded', 'extracted', 'rsynced', 'patched', 'configured', 'built', 'installed'):
                (folder / f'.stamp_{stamp}').write_text(name)
            for file in files:
                (folder / file).touch()

    def run_it(self, variant='public', carried=True):
        for name in ('y2-mtp-1', 'reborn-2') if carried else ():
            (self.out / 'buildroot/build' / name / 'LICENSE').unlink(missing_ok=True)
        script = (IMAGE / 'helpers/legal.sh').read_text().replace('/tmp/git-unknown', str(self.root / 'git-unknown'))
        return subprocess.run(['sh', '-c', script, 'legal.sh', variant], capture_output=True, text=True, env={
            'PATH': f'{self.root / "bin"}:{os.environ["PATH"]}', 'OUT': str(self.out), 'TRIAL': str(self.root),
            'BRSRC': '/buildroot', 'PROJECT': '/project'})

    def stamps(self, name):
        return {path.name for path in (self.out / 'buildroot/build' / name).glob('.stamp_*') if path.stat().st_size}

    def test_only_what_the_branches_left_as_stamps_is_unpacked_again(self):
        ran = self.run_it()
        self.assertEqual(ran.returncode, 0, ran.stdout + ran.stderr)
        for name in ('y2-mtp-1', 'reborn-2'):
            self.assertEqual(self.stamps(name), {'.stamp_configured', '.stamp_built', '.stamp_installed'})
        for name in ('zlib-3', 'y2-codec-experiments-1'):
            self.assertEqual(len(self.stamps(name)), 7)
        self.assertIn('legal-info', (self.out / 'buildroot/legal-info/argv').read_text())

    def test_a_private_root_is_refused(self):
        ran = self.run_it('private')
        self.assertNotEqual(ran.returncode, 0)
        self.assertFalse((self.out / 'buildroot/legal-info').exists())

    def test_a_package_that_is_built_again_fails_it(self):
        for step in STEPS:
            (self.root / 'more').write_text(f'\033[7m>>> zlib 3 {step}\033[27m\n')
            with self.subTest(step):
                ran = self.run_it()
                self.assertNotEqual(ran.returncode, 0)
                self.assertIn('zlib', ran.stdout)

    def test_a_failure_and_an_unanswered_git_query_fail_it(self):
        (self.root / 'more').write_text('')
        make = self.root / 'bin/make'
        make.write_text(MAKE + f'echo git what > {self.root}/git-unknown\n')
        self.assertNotEqual(self.run_it().returncode, 0)
        make.write_text(MAKE)
        self.assertEqual(self.run_it().returncode, 0)  # the list of an earlier step is not this one's
        (self.root / 'fails').touch()
        self.assertNotEqual(self.run_it().returncode, 0)

    def test_nothing_to_unpack_is_an_error(self):
        for name in ('y2-mtp-1', 'reborn-2'):
            (self.out / 'buildroot/build' / name / 'LICENSE').touch()
        self.assertNotEqual(self.run_it(carried=False).returncode, 0)


class Stage(unittest.TestCase):
    def reached(self, target):
        seen, todo = set(), [target]
        while todo:
            name = todo.pop()
            if name in seen or name not in stages():
                continue
            seen.add(name)
            base, steps = stages()[name]
            todo += [base, *re.findall(r'\bfrom=([\w-]+)', '\n'.join(rest for _, rest in steps))]
        return seen

    def test_no_other_target_makes_it(self):
        self.assertIn('legal-run', self.reached('legal'))
        self.assertIn('rootfs', self.reached('legal'))
        for target in (*build.TARGETS, 'package'):
            self.assertNotIn('legal-run', self.reached(target), target)

    def test_it_brings_the_roots_stamp_and_every_result(self):
        text = text_of('legal')
        self.assertIn('--from=root-test /root-test /checks/root', text)
        for name in ('buildroot/legal-info', 'installed-arm-tools.json', 'arm-*', 'versions.json'):
            self.assertIn('$WORK/Y2Linux/out/$NAME/' + name, text)

    def test_every_source_of_our_packages_is_there(self):
        """A package whose folder is missing would be left out of the archives or packed incomplete."""
        copies = [rest.split() for word, rest in stages()['legal-run'][1] if word == 'COPY']
        project = [part for parts in copies if '--from=proj' in parts for part in parts]
        sites = 0
        for make in (PROJECT / 'buildroot/package').glob('*/*.mk'):
            for site in re.findall(r'^\w+_SITE = \$\(BR2_EXTERNAL_Y2LINUX_PATH\)/\.\./(\S+)$', make.read_text(), re.M):
                sites += 1
                self.assertIn(site, project, make.name)
        self.assertEqual(sites, 6)
        self.assertFalse([part for parts in copies for part in parts if part.startswith('--exclude')])
        self.assertTrue(any('--from=reborn' in parts and parts[-2:] == ['.', '$REBORN/'] for parts in copies))
        self.assertTrue(any('--from=dl' in parts and 'y2-*' in parts for parts in copies))

    def test_the_installed_programs_are_checked_without_a_user_namespace(self):
        steps = [rest for word, rest in stages()['legal-run'][1] if word == 'RUN']
        text = '\n'.join(steps)
        self.assertIn('check_elf.py $OUT/buildroot/target', text)
        self.assertRegex(text, r'check_installed_arm\.py --build \$OUT --chroot')
        self.assertNotIn('security=insecure', '\n'.join(rest for _, rest in instructions()))
        at = [n for n, (word, rest) in enumerate(stages()['legal-run'][1]) if (word, rest) == ('USER', 'root')]
        chroot = [n for n, (_, rest) in enumerate(stages()['legal-run'][1]) if '--chroot' in rest]
        self.assertLess(at[0], chroot[0])


if __name__ == '__main__':
    unittest.main()
