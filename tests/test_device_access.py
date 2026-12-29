"""The devices and settings the player needs belong to its groups. The script runs for real on a
made-up tree; chgrp and chmod only write down their arguments."""
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
OVERLAY = ROOT / 'buildroot/board/y2/production-overlay'
SCRIPT = OVERLAY / 'usr/libexec/y2/device-access'
INIT = OVERLAY / 'etc/init.d'
PACKAGE = ROOT / 'buildroot/package/reborn'
SESSION = ROOT / 'buildroot/package/y2-session'
SH = shutil.which('busybox') and ['busybox', 'sh'] or ['sh']
MISSING = 'the script is missing'

PANEL = 'sys/devices/platform/panel/backlight/panel'
CODEC = 'sys/devices/platform/i2c/0-0030'
BACKLIGHT = 'sys/class/backlight/panel'
I2C = 'sys/bus/i2c/devices/0-0030'
TUNER = 'sys/devices/platform/18070000.connectivity/fm'
FM = {
    TUNER + '/power': (991, '0660'),
    TUNER + '/frequency': (991, '0660'),
    TUNER + '/scan': (991, '0660'),
    TUNER + '/signal': (991, '0440'),
    TUNER + '/state': (991, '0440'),
}
DEVICES = {
    'dev/dri/card0': (28, '0660'),
    'dev/dri/card1': (28, '0660'),
    'dev/dri/renderD128': (993, '0660'),
    'dev/input/event0': (992, '0660'),
    'dev/input/event12': (992, '0660'),
    'dev/snd/controlC0': (29, '0660'),
    'dev/snd/pcmC0D0p': (29, '0660'),
    'dev/y2-vdec': (28, '0660'),
    'dev/y2-workload': (991, '0620'),
    BACKLIGHT + '/bl_power': (991, '0664'),
    BACKLIGHT + '/brightness': (991, '0664'),
    I2C + '/y2_hp/hold': (991, '0664'),
    **FM,
}
# These stay root's.
OTHERS = ('dev/y2input0', 'dev/fm', 'dev/rfkill', 'dev/input/mice', 'dev/snd/by-path/inside',
          BACKLIGHT + '/actual_brightness', TUNER + '/seek')


class DeviceAccess(unittest.TestCase):
    def setUp(self):
        self.assertTrue(SCRIPT.is_file(), MISSING)
        temp = tempfile.TemporaryDirectory(prefix='da-')
        self.addCleanup(temp.cleanup)
        self.temp = Path(temp.name)
        self.root = self.temp / 'root'
        self.log = self.temp / 'calls'
        (self.root / 'dev').mkdir(parents=True)
        (self.root / 'dev/kmsg').write_text('')

    def put(self, name):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('')
        return path

    def link(self, name, target):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.symlink_to(self.root / target)

    def tree(self, names):
        """The named files; the entries under sys are links to folders, as the kernel makes them."""
        for folder in (PANEL, CODEC):
            (self.root / folder).mkdir(parents=True)
        self.link(BACKLIGHT, PANEL)
        self.link(I2C, CODEC)
        for name in names:
            self.put(name)

    def run_script(self, fail=()):
        """Run the script on the tree; `fail` names (program, path) calls that end with 1."""
        text = SCRIPT.read_text()
        for program in ('chgrp', 'chmod'):
            stand_in = self.temp / program
            cases = ''.join(f'[ "{program} $2" != "{p} {self.root / n}" ] || exit 1\n' for p, n in fail)
            stand_in.write_text(f'#!/bin/sh\necho "{program} $*" >> {self.log}\n{cases}')
            stand_in.chmod(0o755)
            # BusyBox sh runs its own applets whatever PATH says, so the calls are rewritten.
            text, count = re.subn(rf'\b{program} "', f'{stand_in} "', text)
            self.assertGreater(count, 0, program)
        script = self.temp / 'script'
        script.write_text(text)
        self.log.write_text('')
        result = subprocess.run([*SH, str(script), str(self.root)], capture_output=True, text=True,
                                timeout=30)
        self.assertEqual((result.returncode, result.stderr), (0, ''))
        prefix = str(self.root) + '/'
        return [tuple(line.replace(prefix, '').split()) for line in self.log.read_text().splitlines()]

    def kmsg(self):
        return (self.root / 'dev/kmsg').read_text().splitlines()

    def expected(self):
        return sorted([('chgrp', str(group), name) for name, (group, _) in DEVICES.items()]
                      + [('chmod', mode, name) for name, (_, mode) in DEVICES.items()])

    def test_each_device_goes_to_its_group(self):
        self.tree([*DEVICES, *OTHERS])
        self.assertEqual(sorted(self.run_script()), self.expected())
        self.assertEqual(self.kmsg(), [])

    def test_a_missing_device_is_passed_over(self):
        self.assertEqual(self.run_script(), [])
        self.assertEqual(self.kmsg(), [])
        self.put('dev/y2-workload')
        self.assertEqual(self.run_script(),
                         [('chgrp', '991', 'dev/y2-workload'), ('chmod', '0620', 'dev/y2-workload')])
        self.assertEqual(self.kmsg(), [])

    def test_fm_goes_to_the_player(self):
        for names in (list(FM), [TUNER + '/power']):
            with self.subTest(names=names):
                for name in names:
                    self.put(name)
                calls = self.run_script()
                for name in names:
                    group, mode = FM[name]
                    self.assertEqual([call for call in calls if call[2] == name],
                                     [('chgrp', str(group), name), ('chmod', mode, name)])
                self.assertEqual(len(calls), 2 * len(names))
                self.assertEqual(self.kmsg(), [])
                shutil.rmtree(self.root / TUNER)

    def test_fm_seek_stays_roots(self):
        for name in (*FM, TUNER + '/seek'):
            self.put(name)
        given = {name for _, _, name in self.run_script()}
        self.assertIn(TUNER + '/scan', given, 'no FM file is given')
        self.assertNotIn(TUNER + '/seek', given)

    def test_a_link_is_never_followed(self):
        self.tree([])
        self.put('dev/elsewhere')
        for name in DEVICES:
            self.link(name, 'dev/elsewhere')
        self.assertEqual(self.run_script(), [])
        self.assertEqual(self.kmsg(), [])

    def test_the_group_is_set_before_the_mode(self):
        self.tree(DEVICES)
        calls = self.run_script()
        for name, (group, mode) in DEVICES.items():
            self.assertEqual([call for call in calls if call[2] == name],
                             [('chgrp', str(group), name), ('chmod', mode, name)])
        # A failed line is reported, never opens the mode, and does not stop the others.
        bad_group, bad_mode = 'dev/dri/card0', 'dev/input/event0'
        calls = self.run_script(fail=[('chgrp', bad_group), ('chmod', bad_mode)])
        self.assertEqual(sorted(calls), [c for c in self.expected() if c != ('chmod', '0660', bad_group)])
        lines = self.kmsg()
        self.assertEqual(len(lines), 2, lines)
        for name in (bad_group, bad_mode):
            self.assertEqual(sum(line.endswith(str(self.root / name)) for line in lines), 1, lines)

    def test_it_runs_before_the_player(self):
        start = INIT / 'S02y2-access'
        self.assertTrue(start.is_file(), MISSING)
        names = sorted(path.name for folder in (INIT, PACKAGE, SESSION) for path in folder.iterdir())
        self.assertLess(names.index('S02y2-access'), names.index('S02y2-data'))
        self.assertLess(names.index('S02y2-access'), names.index('S90y2-session'))
        self.assertIn('/usr/libexec/y2/device-access', start.read_text().splitlines())
        for script in (start, SCRIPT):
            self.assertEqual(script.stat().st_mode & 0o111, 0o111, script.name)


if __name__ == '__main__':
    unittest.main()
