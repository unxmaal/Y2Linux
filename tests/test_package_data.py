"""Y2DATA.img of a first install: two packagings of one build make the same image."""
import json
import os
from pathlib import Path
import tempfile
import time
import unittest

from tools.production import package, validate

PROJECT = Path(__file__).resolve().parents[1]
BUILD = os.environ.get('Y2_TEST_ARM_BUILD')
EPOCH = json.loads((PROJECT / 'buildroot/inputs.lock.json').read_text())['source_date_epoch']


def program(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text('#!/bin/sh\n' + text)
    path.chmod(0o755)


class Data(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def test_the_file_system_is_made_at_the_builds_epoch(self):
        host = self.root / 'buildroot/host'
        program(host / 'bin/fakeroot', 'shift\nexec "$@"\n')
        # SOURCE_DATE_EPOCH also holds back the files' own times; E2FSPROGS_FAKE_TIME does not.
        program(host / 'sbin/mkfs.ext4', f'echo "$SOURCE_DATE_EPOCH" > {self.root}/epoch\n')
        program(self.root / 'path/chown', 'exit 0\n')
        path = os.environ['PATH']
        self.addCleanup(os.environ.__setitem__, 'PATH', path)
        os.environ['PATH'] = f'{self.root}/path:{path}'
        package.data_image(self.root, self.root / 'seed', self.root / 'Y2DATA.img', b'')
        self.assertEqual((self.root / 'epoch').read_text(), f'{EPOCH}\n')

    def test_every_package_holds_the_recovery_it_was_built_with(self):
        built, out = self.root / 'built', self.root / 'out'
        built.mkdir(), out.mkdir()
        recovery = b'ANDROID!'.ljust(48, b'\1') + b'Y2Recovery-1'.ljust(16, b'\0') + bytes(4096)
        (built / 'RECOVERY.img').write_bytes(recovery)
        record = {'recovery_image': package.recovery_image(built, out)}
        self.assertEqual((out / 'RECOVERY.img').read_bytes(), recovery)
        self.assertEqual(record['recovery_image']['target_partition'], 'RECOVERY')
        validate.validate_recovery(out, record)
        for wrong in (recovery.replace(b'Y2Recovery-1', b'Y2Linux-M1\0\0'), recovery + b'1', bytes(4096)):
            (out / 'RECOVERY.img').write_bytes(wrong)
            with self.assertRaises(Exception):
                validate.validate_recovery(out, record)

    @unittest.skipUnless(BUILD, 'Y2_TEST_ARM_BUILD: a finished build, for its mkfs')
    def test_two_images_of_one_build_are_the_same(self):
        images = []
        (self.root / 'buildroot').symlink_to(Path(BUILD).resolve() / 'buildroot')
        for name in 'ab':
            images.append(self.root / f'{name}.img')
            package.data_image(self.root, self.root / f'seed-{name}', images[-1], b'')
            time.sleep(1.1)
        self.assertEqual(*[package.digest(image) for image in images])


if __name__ == '__main__':
    unittest.main()
