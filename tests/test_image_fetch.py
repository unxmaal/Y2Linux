"""tools/image/fetch.py fills the folders the build in containers reads, on a clean checkout."""
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from tools.image import fetch


class Fetch(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.project = Path(temp.name) / 'Y2Linux'
        self.source = self.project / '.cache/sources/buildroot-1'
        self.source.mkdir(parents=True)
        self.done, self.fail = [], None

    def run_it(self):
        def run(line, **more):
            line = [str(part) for part in line]
            self.done.append(line[-1])
            if line[0] == 'make':
                self.make = line
                self.configured = Path(more['env']['Y2_ARTIFACT_DIR'])
                self.assertTrue(self.configured.is_dir())
            if line[-1] == self.fail:
                raise subprocess.CalledProcessError(2, line)

        def step(name):
            return lambda *args: self.done.append((name, *args))
        with mock.patch.object(fetch.subprocess, 'run', run), \
                mock.patch.object(fetch, 'buildroot_source', lambda _: (self.source, {})), \
                mock.patch.object(fetch, 'modernize', step('modernize')), \
                mock.patch.object(fetch, 'ffmpeg9', step('ffmpeg9')):
            fetch.fetch(self.project)

    def test_everything_in_the_order_the_build_needs(self):
        self.run_it()
        packages = self.project / '.cache/buildroot-dl'
        self.assertEqual(self.done, ['tools/build/prepare.py', ('modernize', self.source),
                                     ('ffmpeg9', self.source, packages), 'y2_production_defconfig', 'source'])
        self.assertIn(f'BR2_DL_DIR={packages}', self.make)
        self.assertIn(f'BR2_EXTERNAL={self.project}/buildroot', self.make)
        self.assertIn(f'O={self.configured}', self.make)

    def test_the_configuration_is_gone_afterwards_also_when_a_download_fails(self):
        for self.fail in (None, 'source'):
            with self.subTest(self.fail):
                if self.fail:
                    with self.assertRaises(subprocess.CalledProcessError):
                        self.run_it()
                else:
                    self.run_it()
                self.assertFalse(self.configured.exists())

    def test_it_starts_as_a_script(self):
        script = Path(fetch.__file__)
        done = subprocess.run(['python3', str(script), '--help'], capture_output=True, text=True, cwd='/')
        self.assertEqual(done.returncode, 0, done.stderr)


if __name__ == '__main__':
    unittest.main()
