"""A resumed build (tools/production/build.py) makes every changed package of ours again."""
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock

from tests.test_image_contexts import commit
from tools.production import build

PROJECT = Path(__file__).resolve().parents[1]
PATCHED = sorted(path.name for path in (PROJECT / 'buildroot/patches').iterdir() if path.is_dir())
PACKAGES = sorted(path.parent.name for path in (PROJECT / 'buildroot/package').glob('*/*.mk'))
CLEAN = '-dirclean'


@unittest.skipUnless(shutil.which('git'), 'needs git')
class Resumed(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.project, self.out, reborn = root / 'linux', root / 'linux/out/b', root / 'reborn'
        names = ['buildroot/inputs.lock.json', 'tools/production/modernize_buildroot.py',
                 'tools/production/ffmpeg9.py', 'tools/production/build.py',
                 *(f'buildroot/patches/{name}/a' for name in PATCHED), *(f'buildroot/package/{name}/{name}.mk' for name in PACKAGES)]
        commit(self.project, dict.fromkeys(names, 'x\n'))
        commit(reborn, {'a': 'a\n'})
        (self.out / 'buildroot').mkdir(parents=True)
        (self.out / 'buildroot/.config').write_text('BR2_PACKAGE_Y2_HOME=y\n')
        patch = mock.patch.object(build, 'REBORN', reborn)
        patch.start()
        self.addCleanup(patch.stop)

    def built(self, reborn=True):
        """The packages one build makes afresh."""
        cleaned = []

        def run(line, log):
            cleaned.extend(word.removesuffix(CLEAN) for word in line if word.endswith(CLEAN))
            if line[-1] == 'all':
                for name in [*PACKAGES, 'fdk-aac', 'bluez-alsa', 'bluez5_utils', 'ffmpeg']:
                    (self.out / f'buildroot/build/{name}-1').mkdir(parents=True, exist_ok=True)
        build.build_userspace(self.project, self.out, Path('/br'), run, False, reborn)
        return set(cleaned)

    def test_a_change_in_any_package_folder_is_built(self):
        self.built()
        always = self.built()
        for name in PACKAGES:
            commit(self.project, {f'buildroot/package/{name}/more': 'y\n'})
            with self.subTest(name):
                self.assertIn(name, self.built())
                self.assertEqual(self.built(), always)

    def test_the_launcher_is_built_again_where_it_is_the_home(self):
        self.built(reborn=False)
        self.assertIn('y2-home', self.built(reborn=False))
        self.assertNotIn('reborn', self.built(reborn=False))

    def test_nothing_changed_builds_no_large_package(self):
        self.built()
        self.assertFalse(self.built() & {'reborn', 'y2-platform', 'y2-tailscale', 'ffmpeg', 'fdk-aac', 'bluez5_utils'})
