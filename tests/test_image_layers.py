"""tools/image/helpers/layers.py: which layer a third-party package is built in, and the proof that it
is the same package there. A small Buildroot stands in for the real one."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

HELPERS = Path(__file__).resolve().parents[1] / 'tools/image/helpers'
spec = importlib.util.spec_from_file_location('layers', HELPERS / 'layers.py')
layers = importlib.util.module_from_spec(spec)
spec.loader.exec_module(layers)

# What layers.py asks of make: the configuration, show-info and printvars. A package's folder has
# its options (Config.in) and its recipe (NAME.mk: "option variable value" lines, "-" for always).
MAKE = r'''#!%s
import json, os, re, sys
from pathlib import Path
words = [a for a in sys.argv[1:] if not a.startswith('-')]
source = Path(sys.argv[sys.argv.index('-C') + 1])
given = dict(w.split('=', 1) for w in words if '=' in w)
out, external = Path(given['O']), Path(given['BR2_EXTERNAL'])
if words[-1].endswith('_defconfig'):
    out.mkdir(parents=True, exist_ok=True)
    (out / '.config').write_text((external / 'configs' / words[-1]).read_text())
    sys.exit()
config = (out / '.config').read_text().splitlines()
recipes, folders = {}, [*source.glob('package/*'), *external.glob('package/*')]
for folder in folders:
    for mk in folder.glob('*.mk'):
        values = {'DEPENDENCIES': [], 'CONF_OPTS': [], 'RDEPENDENCIES': [str(len(config))]}
        for line in mk.read_text().splitlines():
            option, name, value = line.split(' ', 2)
            if option == '-' or option + '=y' in config:
                values.setdefault(name, []).append(value)
        recipes[mk.stem] = (folder, values)
on = [n for n in recipes if 'BR2_PACKAGE_' + n.upper().replace('-', '_') + '=y' in config]
if words[-1] == 'show-info':
    print(json.dumps({n: {'type': 'target', 'dependencies': recipes[n][1]['DEPENDENCIES'], 'dl_dir': n,
                          'downloads': [n], 'package_dir': os.path.relpath(recipes[n][0], source)
                          if source in recipes[n][0].parents else str(recipes[n][0])} for n in on}))
elif given['VARS'] == 'PACKAGES':
    print('PACKAGES=' + ' '.join(on))
else:
    for n, (_, values) in recipes.items():
        for name, value in values.items():
            full = n.upper().replace('-', '_') + '_' + name
            if any(full.startswith(p[:-1]) for p in given['VARS'].split()):
                print(full + '=' + ' '.join(value))
''' % sys.executable


class Division(unittest.TestCase):
    DEPENDS = {'mesa': ['tool', 'zlib'], 'zlib': [], 'tool': [], 'app': ['zlib'], 'leaf': []}

    def test_a_package_comes_with_what_it_depends_on(self):
        where = layers.divide(list(self.DEPENDS), self.DEPENDS, [['tool'], ['mesa'], ['app']])
        self.assertEqual(where, {'tool': 0, 'mesa': 1, 'zlib': 1, 'app': 2, 'leaf': 3})

    def test_a_new_package_is_built_last(self):
        before = layers.divide(list(self.DEPENDS), self.DEPENDS, [['tool'], ['mesa'], ['app']])
        more = {**self.DEPENDS, 'new': ['app', 'tool-of-new'], 'tool-of-new': []}
        after = layers.divide([*self.DEPENDS, 'new'], more, [['tool'], ['mesa'], ['app']])
        self.assertEqual(after, {**before, 'new': 3, 'tool-of-new': 3})

    def test_a_name_that_is_gone_fails(self):
        with self.assertRaisesRegex(SystemExit, 'gone'):
            layers.divide(list(self.DEPENDS), self.DEPENDS, [['tool', 'gone']])

    def test_a_recipe_is_not_mixed_with_one_of_a_longer_name(self):
        text = 'BLUEZ_VERSION=1\nBLUEZ_HEADERS_VERSION=2\nmore of it\nBLUEZ_CMDS=a\n\tb=c\n'
        self.assertEqual(layers.recipes(text, ['bluez'], ['bluez-headers']),
                         {'bluez': {'BLUEZ_VERSION': '1', 'BLUEZ_CMDS': 'a\n\tb=c'}})


class Plan(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.top)
        self.source = self.top / 'p/.cache/sources/buildroot-1'
        self.external = self.top / 'p/buildroot'
        for name, recipe in (('tool', '- X 1'), ('player', '- DEPENDENCIES tool\n'
                             'BR2_PACKAGE_CODEC CONF_OPTS --with-codec\nBR2_PACKAGE_CODEC DEPENDENCIES codec'),
                             ('codec', '- X 1'), ('leaf', '- X 1'), ('off', '- X 1')):
            self.package(name, recipe)
        (self.source / 'Makefile').write_text('all:\n')
        with tarfile.open(self.top / 'buildroot-1.tar.xz', 'w:xz') as t:
            t.add(self.source, 'buildroot-1')
        for name in ('configs', 'package/choice'):
            (self.external / name).mkdir(parents=True)
        (self.external / 'external.mk').write_text('')
        (self.external / 'external.desc').write_text('name: Y2LINUX\n')
        (self.external / 'patches').mkdir()
        (self.external / 'patches/player.patch').write_text('in the source already\n')
        (self.external / 'package/choice/Config.in').write_text('config BR2_PACKAGE_CHOICE\n')
        (self.external / 'Config.in').write_text('source "$BR2_EXTERNAL_Y2LINUX_PATH/package/choice/Config.in"\n')
        self.configure('TOOL', 'PLAYER', 'CODEC', 'LEAF')
        (self.top / 'bin').mkdir()
        (self.top / 'bin/make').write_text(MAKE)
        (self.top / 'bin/make').chmod(0o755)
        path = os.environ['PATH']
        os.environ['PATH'] = f'{self.top}/bin:{path}'
        self.addCleanup(os.environ.__setitem__, 'PATH', path)

    def package(self, name, recipe):
        folder = self.source / 'package' / name
        folder.mkdir(parents=True, exist_ok=True)
        (folder / 'Config.in').write_text(f'config BR2_PACKAGE_{name.upper()}\n\tbool "x"\n')
        (folder / f'{name}.mk').write_text(recipe + '\n')

    def configure(self, *names, more=()):
        (self.external / 'configs/y2_production_defconfig').write_text('\n'.join(
            ['BR2_arm=y', 'BR2_ROOTFS_POST_BUILD_SCRIPT="x"', '# BR2_PACKAGE_OFF is not set', *more]
            + [f'BR2_PACKAGE_{n}=y' for n in names]) + '\n')

    def plan(self, groups=(['tool'], ['player'])):
        out = Path(tempfile.mkdtemp(dir=self.top)) / 'plan'
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            layers.plan(self.source, self.top / 'buildroot-1.tar.xz', self.external, out, list(groups))
        return {str(p.relative_to(out)): p.read_text() for p in sorted(out.rglob('*')) if p.is_file()}

    def layer(self, files, number):
        return {name: text for name, text in files.items() if name.startswith(f'{number}/')}

    CONFIG = '/project/buildroot/configs/y2_production_defconfig'

    def test_a_layer_is_given_its_options_and_the_last_one_all(self):
        files = self.plan()
        self.assertEqual(files['0' + self.CONFIG], 'BR2_arm=y\nBR2_PACKAGE_TOOL=y\n')
        self.assertEqual(files['1' + self.CONFIG],
                         'BR2_arm=y\nBR2_PACKAGE_TOOL=y\nBR2_PACKAGE_PLAYER=y\nBR2_PACKAGE_CODEC=y\n')
        self.assertEqual(files['2' + self.CONFIG],
                         (self.external / 'configs/y2_production_defconfig').read_text())
        self.assertFalse([name for name in files if '/patches/' in name])
        self.assertEqual([files[f'{n}/packages'].split() for n in range(3)],
                         [['tool'], ['codec', 'player'], ['leaf']])

    def test_a_new_package_changes_only_the_last_layer(self):
        self.package('new', '- DEPENDENCIES tool')
        before = self.plan()
        self.configure('TOOL', 'PLAYER', 'CODEC', 'LEAF', 'NEW')
        after = self.plan()
        for number, same in ((0, True), (1, True), (2, False)):
            self.assertEqual(self.layer(before, number) == self.layer(after, number), same, number)

    def test_a_patch_changes_only_the_layer_of_its_package_and_a_removed_file_is_told(self):
        folder = self.source / 'package/player'
        with tarfile.open(self.top / 'buildroot-1.tar.xz', 'w:xz') as t:
            (folder / '0001-old.patch').write_text('old\n')
            t.add(self.source, 'buildroot-1')
        before = self.plan()
        (folder / '0001-old.patch').unlink()
        (folder / '0002-ours.patch').write_text('ours\n')
        after = self.plan()
        for number, same in ((0, True), (1, False), (2, True)):
            self.assertEqual(self.layer(before, number) == self.layer(after, number), same, number)
        inside = '.cache/sources/buildroot-1/package/player/'
        self.assertEqual(after[f'1/project/{inside}0002-ours.patch'], 'ours\n')
        self.assertEqual(after['1/removed'], f'{inside}0001-old.patch\n')

    def test_a_partner_added_later_joins_the_layer_of_the_package_that_uses_it(self):
        self.configure('TOOL', 'PLAYER', 'LEAF')
        self.assertEqual(self.plan()['1/packages'].split(), ['player'])
        self.configure('TOOL', 'PLAYER', 'LEAF', 'CODEC')
        self.assertEqual(self.plan()['1/packages'].split(), ['codec', 'player'])

    def test_a_package_that_would_be_built_otherwise_in_its_layer_fails(self):
        # It reads the leaf's option and does not depend on it: only the comparison can know.
        self.package('player', '- DEPENDENCIES tool\nBR2_PACKAGE_LEAF CONF_OPTS --with-leaf')
        with self.assertRaises(SystemExit) as failed:
            self.plan()
        for word in ('player in layer 1: PLAYER_CONF_OPTS', 'there: ',
                     'whole: --with-leaf'):
            self.assertIn(word, str(failed.exception))

    def test_an_option_of_no_package_goes_to_the_first_that_reads_it(self):
        self.package('player', '- DEPENDENCIES tool\nBR2_PACKAGE_CHOICE CONF_OPTS --with-choice')
        self.configure('TOOL', 'PLAYER', 'LEAF', more=['BR2_PACKAGE_CHOICE=y'])
        files = self.plan()
        self.assertIn('BR2_PACKAGE_CHOICE=y', files['1' + self.CONFIG])
        self.assertIn('1/project/buildroot/package/choice/Config.in', files)
        self.assertEqual(files['0/project/buildroot/Config.in'], '')
        self.assertIn('choice', files['1/project/buildroot/Config.in'])

    def test_each_layer_is_given_all_its_archives_and_a_missing_one_is_named(self):
        out, downloads = self.top / 'o', self.top / 'dl'
        for number, names in enumerate(('a\n', 'a\nb\n')):
            (out / str(number)).mkdir(parents=True)
            (out / str(number) / 'archives').write_text(names)
        (downloads / 'a').mkdir(parents=True)
        (downloads / 'a/a.tar').write_text('a')
        # A folder's own order is the file system's: tmpfs gives the newest first.
        listed = Path.iterdir
        with mock.patch.object(Path, 'iterdir', lambda p: iter(sorted(listed(p), reverse=True))), \
                self.assertRaisesRegex(SystemExit, 'no archive of b'):
            layers.archives(out, downloads)
        for number in range(2):
            shutil.rmtree(out / str(number) / 'dl')
        (downloads / 'b').mkdir()
        (downloads / 'b/b.tar').write_text('b')
        layers.archives(out, downloads)
        self.assertEqual(sorted(str(p.relative_to(out)) for p in out.rglob('*.tar')),
                         ['0/dl/a/a.tar', '1/dl/a/a.tar', '1/dl/b/b.tar'])


class LayerStep(unittest.TestCase):
    """layer.sh, with a make that says what it builds."""

    LINE = '\t\t\trsync -a --hard-links --link-dest=$(PER_PACKAGE_DIR)/$(pkg)/$(2)/ \\\n'

    def step(self, number, packages, builds, more=''):
        top = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, top)
        for name in ('bin', 'br/package', 'project', 'tmp', 'out', 'lib'):
            (top / name).mkdir(parents=True)
        (top / 'project/gone').write_text('')
        (top / 'tmp/removed').write_text('gone\n')
        (top / 'tmp/packages').write_text(''.join(p + '\n' for p in packages))
        (top / 'br/package/pkg-utils.mk').write_text(self.LINE)
        (top / 'bin/make').write_text('#!/bin/sh\ncat $BRSRC/package/pkg-utils.mk > $OUT/seen\n'
                                      + ''.join(f"echo '>>> {b} 1 Building'\n" for b in builds) + more)
        (top / 'bin/make').chmod(0o755)
        shutil.copy(HELPERS / 'rsync_guard.sh', top / 'lib')
        script = (HELPERS / 'layer.sh').read_text().replace('/tmp/', f'{top}/tmp/') \
            .replace('/usr/local/lib/', f'{top}/lib/')
        done = subprocess.run(['sh', '-c', script, 'layer.sh', str(number)], capture_output=True, text=True,
                              env={'PATH': f'{top}/bin:/usr/bin:/bin', 'OUT': f'{top}/out',
                                   'BRSRC': f'{top}/br', 'PROJECT': f'{top}/project'})
        return top, done

    def test_it_builds_its_packages_and_leaves_buildroot_as_it_was(self):
        for number, linked in ((0, True), (1, False)):
            top, done = self.step(number, ['a', 'b'], ['a', 'b'])
            self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
            self.assertEqual((top / 'br/package/pkg-utils.mk').read_text(), self.LINE)
            self.assertEqual('--hard-links' in (top / 'out/seen').read_text(), linked)
            self.assertIn('--link-dest', (top / 'out/seen').read_text())
            self.assertFalse((top / 'project/gone').exists())

    def test_two_jobs_that_write_on_one_line_are_told_apart(self):
        more = "echo 'checking for sin... >>> b  Extracting'\necho '>>> import b'\n"
        top, done = self.step(1, ['a', 'b'], ['a'], more)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertEqual((top / 'out/logs/third-1.built').read_text(), 'a\nb\n')

    def test_a_package_of_another_layer_fails_it(self):
        _, done = self.step(1, ['b'], ['a', 'b'])
        self.assertNotEqual(done.returncode, 0)
        self.assertIn('another layer: a', done.stdout)


if __name__ == '__main__':
    unittest.main()
