"""check_installed_arm.py: how y2-audio-contract is started, by bwrap or by chroot. On a made-up root with
stand-ins, and with Y2_TEST_ARM_BUILD, the output folder of a build, on a real one, both ways."""
# SPDX-License-Identifier: GPL-2.0-only
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

PROJECT = Path(__file__).resolve().parents[1]
SCRIPT = PROJECT / 'tools/production/check_installed_arm.py'
BUILD = os.environ.get('Y2_TEST_ARM_BUILD')
# Answers for qemu-arm.
QEMU = r'''#!/usr/bin/env python3
import json, sys
words = sys.argv[1:]
program = next(word for word in words if '/target/usr/' in word).rsplit('/', 1)[1]
print({'y2-platform': json.dumps(
           {'schema': 'org.y2linux.status/v1', 'record': {'y2linux_commit': None}} if 'status' in words else
           {'schema': 'org.y2linux.health/v1', 'state': 'UNAVAILABLE'}),
       'reborn': json.dumps({'session_schema': 3, 'settings': {'volume': 1}}),
       'reborn-bench': json.dumps({'database': {}, 'scan': {}}),
       'bluealsad': 'SBC AAC LDAC'}.get(program, 'contract'))
'''
# Stands for bwrap and for chroot: notes what it was given and what the root held then.
START = r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
here = Path(__file__).resolve().parents[1]
target = here / 'build/buildroot/target'
null, qemu = target / 'dev/null', target / 'run/qemu'
(here / 'started.json').write_text(json.dumps({
    'argv': [Path(sys.argv[0]).name, *sys.argv[1:]], 'alsa': os.environ.get('ALSA_CONFIG_PATH'),
    'qemu': qemu.is_file() and os.access(qemu, os.X_OK), 'null': null.is_file() and null.stat().st_size == 0}))
if (here / 'writes').exists():
    null.write_text('x')
if (here / 'fails').exists():
    sys.exit(1)
print(json.dumps({'combinations': [{'accepted_constraints': True}] * 16, 'physical_qualification': False,
                  'pcm_started': False}))
'''


class InstalledArm(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.target = self.root / 'build/buildroot/target'
        self.script = self.root / 'tools/production/check_installed_arm.py'
        self.write(self.script, SCRIPT.read_text())
        self.write(self.root / '.cache/environment/usr/bin/qemu-arm', QEMU, 0o755)
        for name in ('bwrap', 'chroot'):
            self.write(self.root / 'bin' / name, START, 0o755)
        self.write(self.root / 'build/versions.json', '{}')
        for name in ('sbin/y2-platform', 'sbin/y2-audio-contract', 'bin/reborn', 'bin/reborn-bench'):
            self.write(self.target / 'usr' / name, name)
        for name in ('usr/lib', 'run', 'dev'):
            (self.target / name).mkdir(exist_ok=True)
        self.write(self.target / 'etc/y2linux/bluetooth-codecs.json', json.dumps({'profile': 'public', 'codecs': {
            name: {'compiled_locally': name != 'aptX', 'platform_qualified': False}
            for name in ('SBC', 'AAC', 'LDAC', 'aptX')}}))

    def write(self, path, text, mode=0o644):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(mode)

    def run_it(self, *more):
        ran = subprocess.run([sys.executable, self.script, '--build', self.root / 'build', *more],
                             env={**os.environ, 'PATH': f'{self.root / "bin"}:{os.environ["PATH"]}'},
                             capture_output=True, text=True)
        started = self.root / 'started.json'
        self.assertTrue(started.exists(), ran.stderr)
        # What was put there for the check is gone again, whatever came of it.
        self.assertEqual([os.listdir(self.target / name) for name in ('run', 'dev')], [[], []])
        return ran, json.loads(started.read_text())

    def test_by_bwrap_as_a_rule(self):
        ran, started = self.run_it()
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertEqual(started['argv'][0], 'bwrap')
        self.assertIn('--unshare-all', started['argv'])
        self.assertFalse(started['qemu'] or started['null'])

    def test_by_chroot_the_same_program_and_the_same_receipt(self):
        by_bwrap = self.run_it()[1]['argv']
        receipt = (self.root / 'build/installed-arm-tools.json').read_bytes()
        ran, started = self.run_it('--chroot')
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertEqual(started['argv'][:2], ['chroot', str(self.target)])
        self.assertEqual(started['argv'][2:], by_bwrap[by_bwrap.index('--') + 1:])
        self.assertEqual(started['alsa'], '/usr/share/alsa/alsa.conf')
        self.assertTrue(started['qemu'] and started['null'])
        self.assertEqual((self.root / 'build/installed-arm-tools.json').read_bytes(), receipt)

    def test_a_check_that_fails_leaves_the_root_as_it_was(self):
        for name in ('fails', 'writes'):
            (self.root / name).touch()
            with self.subTest(name):
                self.assertNotEqual(self.run_it('--chroot')[0].returncode, 0)
            (self.root / name).unlink()

    @unittest.skipUnless(BUILD, 'no Y2_TEST_ARM_BUILD: the two ways are compared with stand-ins only')
    def test_both_ways_give_the_same_receipt_on_a_real_root(self):
        shutil.rmtree(self.target)
        (self.root / '.cache/environment/usr/bin/qemu-arm').unlink()
        shutil.copy(PROJECT / '.cache/environment/usr/bin/qemu-arm', self.root / '.cache/environment/usr/bin/')
        shutil.copytree(Path(BUILD) / 'buildroot/target', self.target, symlinks=True)
        shutil.copy(Path(BUILD) / 'versions.json', self.root / 'build/')
        receipts = []
        # unshare -r: chroot is for root, which a BuildKit step is.
        for start, more in (([], []), (['unshare', '-r'], ['--chroot'])):
            subprocess.run([*start, sys.executable, self.script, '--build', self.root / 'build', *more], check=True)
            receipts.append((self.root / 'build/installed-arm-tools.json').read_bytes())
        self.assertEqual(*receipts)


if __name__ == '__main__':
    unittest.main()
