"""The kernel in two layers: the lower one holds only objects that no file of ours outside its key can change."""
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from tests.test_image_dockerfile import IMAGE, stages, text_of

ROOT = IMAGE.parents[1]
CHECK = IMAGE / 'helpers/kernel_base.py'
OURS = ('drivers/y2', 'sound/soc/mediatek/mt6582')


def base_headers():
    """The headers of ours in the lower layer's key, as paths in the project."""
    return {part for word, rest in stages()['kernel-base'][1] if word == 'COPY'
            for part in rest.split() if part.startswith('kernel/') and part.endswith('.h')}


class Layers(unittest.TestCase):
    def test_the_lower_layer_is_given_none_of_our_sources(self):
        self.assertEqual(stages()['kernel-base'][0], 'kernel-patched')
        self.assertEqual(stages()['kernel'][0], 'kernel-base')
        for stage in ('kernel-patched', 'kernel-base'):
            for word, rest in stages()[stage][1]:
                if word != 'COPY' or '--from=proj' not in rest.split():
                    continue
                for part in [p for p in rest.split() if not p.startswith('--')][:-1]:
                    self.assertTrue(part.endswith('.h') or part in (
                        'kernel/patches', 'kernel/config/production.config',
                        'tools/build/check_config.py'), part)

    def test_every_header_the_patched_kernel_includes_is_in_its_key(self):
        todo, seen = [], set()
        for patch in (ROOT / 'kernel/patches').glob('*.patch'):
            for name in re.findall(r'^\+\s*#\s*include\s+["<]([^">]+)[">]', patch.read_text(), re.M):
                if name.startswith('/project/'):
                    todo.append(name.removeprefix('/project/'))
                elif 'drivers/y2/' in name:
                    todo.append('kernel/platform/' + name.split('drivers/y2/')[1])
        while todo:
            name = todo.pop()
            if name not in seen:
                seen.add(name)
                folder = str(Path(name).parent)
                todo += [n.removeprefix('/project/') if n.startswith('/') else f'{folder}/{n}' for n in
                         re.findall(r'^\s*#\s*include\s+"([^"]+)"', (ROOT / name).read_text(), re.M)]
        self.assertTrue(seen)
        self.assertEqual(seen, base_headers())

    def test_the_check_is_a_step_of_the_lower_layer(self):
        text = text_of('kernel-base')
        self.assertIn('helpers/kernel_base.py', text)
        self.assertLess(text.index('KBUILD_MODULES=y .\n'), text.index('python3 /tmp/kernel_base.py /build/kernel'))

    def test_the_upper_layer_makes_the_whole_kernel_from_our_folders(self):
        text = text_of('kernel')
        for name in ('kernel/platform /src/drivers/y2', 'kernel/audio /src/sound/soc/mediatek/mt6582'):
            self.assertIn(name, text)
        self.assertIn('Image zImage modules', text)


class Check(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.top = Path(temp.name)
        self.build = self.top / 'build'
        for name in ('mm', *OURS):
            (self.build / name).mkdir(parents=True)
        self.object('mm/slab.o', '/src/mm/slab.c', '/src/include/linux/slab.h')
        for name in OURS:
            (self.build / name / 'built-in.a').write_text('!<arch>\n')
            (self.build / name / '.built-in.a.cmd').write_text(
                f'savedcmd_{name}/built-in.a := rm -f {name}/built-in.a; ar cDPrST {name}/built-in.a\n')

    def object(self, name, source, *headers):
        path = self.build / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('object')
        lines = ''.join(f'  {h} \\\n' for h in headers)
        (path.parent / f'.{path.name}.cmd').write_text(
            f'savedcmd_{name} := clang -c -o {name} {source}\n\nsource_{name} := {source}\n\n'
            f'deps_{name} := \\\n{lines}\n{name}: $(deps_{name})\n')

    def check(self, *headers):
        return subprocess.run([sys.executable, str(CHECK), str(self.build), *headers],
                              capture_output=True, text=True)

    def refused(self, name, *headers):
        done = self.check(*headers)
        self.assertNotEqual(done.returncode, 0)
        self.assertIn(name, done.stderr)

    def test_a_tree_without_ours_passes(self):
        done = self.check()
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn('1 object', done.stdout)

    def test_an_object_made_from_our_file_fails_the_build(self):
        self.object('drivers/y2/clocks.o', '/src/drivers/y2/clocks.c')
        self.refused('drivers/y2/clocks.o')

    def test_an_object_elsewhere_made_from_our_file_fails_the_build(self):
        self.object('lib/x.o', '/project/kernel/usb/x.c')
        self.refused('lib/x.o')

    def test_an_object_in_our_folder_without_a_record_fails_the_build(self):
        (self.build / 'drivers/y2/left.o').write_text('object')
        self.refused('drivers/y2/left.o')

    def test_a_header_of_ours_is_allowed_only_when_it_is_in_the_key(self):
        name = '/project/kernel/platform/boot.h'
        self.object('drivers/mmc/host.o', '/src/drivers/mmc/host.c', name)
        self.refused(name)
        self.assertEqual(self.check(name).returncode, 0)

    def test_a_header_named_by_a_way_round_is_seen(self):
        self.object('arch/arm/smp.o', '/src/arch/arm/smp.c', '/src/arch/arm/../../drivers/y2/spm.h')
        self.refused('/src/drivers/y2/spm.h')
        self.assertEqual(self.check('/src/drivers/y2/spm.h').returncode, 0)

    def test_a_tree_without_records_fails(self):
        for path in self.build.rglob('.*.cmd'):
            path.unlink()
        self.refused('no object')


if __name__ == '__main__':
    unittest.main()
