"""tools/power-test: the runner against a player made of files, where a sleep is a step of its clock."""
import gzip
import json
import re
from pathlib import Path
import subprocess
import tempfile
import unittest
import importlib.util

ROOT = Path(__file__).resolve().parents[1]
RUN = ROOT / 'tools/power-test/run.sh'
PRESSED, WATCHDOG = 'valid=1 boot_mode=0 boot_reason=0 offline=0\n', 'valid=1 boot_mode=0 boot_reason=3 offline=0\n'


class Runner(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.logs = self.root / 'data/logs/power-test'
        self.logs.mkdir(parents=True)
        self.put('proc/uptime', '100.00 50.00\n')
        self.put('sys/class/power_supply/BAT0/voltage_now', '4100000\n')
        self.put('sys/class/power_supply/y2-usb-presence/online', '0\n')
        self.put('sys/class/backlight/y2-backlight/bl_power', '0\n')
        self.put('sys/module/spm/parameters/maintenance_seconds', '1800\n')
        self.put('sys/devices/platform/10006000.power-controller/state', 'result=0 power=0x3145/0x3145\n')
        self.put('sys/firmware/y2_boot/metadata', PRESSED)
        self.put('sys/firmware/y2_pmic/power_status', 'chrstatus=0x0046\n')
        self.put('sys/bus/platform/drivers/mmc/unbind', '')
        self.put('sys/bus/platform/drivers/mmc/11240000.mmc', '')
        for name in ('bin/busybox', 'usr/sbin/y2-radio', 'usr/bin/aplay',
                     'etc/init.d/S02y2-data', 'etc/init.d/S41y2-connectivity'):
            self.tool(name, f'echo "{name} $*" >>{self.root}/calls')
        # It runs beside the runner and may outlive it: a line written then meets the folder's removal.
        self.tool('usr/libexec/y2-recovery-ui', ':')
        self.plan('')
        self.falls(1000)

    def put(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def tool(self, name, body):
        self.put(name, f'#!/bin/sh\n{body}\n')
        (self.root / name).chmod(0o755)

    def plan(self, text):
        self.put('data/logs/power-test/plan', f'READS=1\nPAUSE=0\nONCE=1\n{text}')

    def falls(self, uv_per_hour, extra=''):
        """A sleep moves the clock by its length and the battery by its share."""
        self.tool('enter', f'''cd {self.root}
read -r up _ <proc/uptime; up=${{up%.*}}; for_s=$1; {extra}
echo "$((up + for_s)).00 1.00" >proc/uptime
read -r uv <sys/class/power_supply/BAT0/voltage_now
echo $((uv - {uv_per_hour} * for_s / 3600)) >sys/class/power_supply/BAT0/voltage_now''')

    def start(self):
        result = subprocess.run(['sh', RUN], env={'PATH': '/usr/sbin:/usr/bin:/sbin:/bin', 'P': str(self.root),
                                                  'ENTER': str(self.root / 'enter')}, capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)

    def rows(self, event):
        lines = (self.logs / 'log.jsonl').read_text().splitlines()
        return [row for row in map(json.loads, lines) if row['event'] == event]

    def calls(self, name):
        path = self.root / 'calls'
        return [line for line in path.read_text().splitlines() if line.startswith(name)] if path.exists() else []

    def test_a_good_start_is_measured_once_and_restarts(self):
        self.start()
        self.assertEqual([(row['with'], row['uv_per_hour'], row['seconds']) for row in self.rows('measured')],
                         [('bare', '1000', '3600')])
        self.assertEqual((len(self.calls('bin/busybox reboot')), self.calls('bin/busybox poweroff'), self.calls('usr/sbin/y2-radio')), (1, [], []))
        self.assertEqual((self.root / 'sys/class/backlight/y2-backlight/bl_power').read_text(), '4\n')
        self.assertEqual(sorted(path.name for path in self.logs.glob('state-*')), ['state-1-slept.gz', 'state-1-start.gz'])
        seen = gzip.decompress((self.logs / 'state-1-slept.gz').read_bytes()).decode()
        self.assertIn('== sys/devices/platform/10006000.power-controller/state\nresult=0 power=0x3145/0x3145\n', seen)
        self.assertIn('== sys/firmware/y2_pmic/power_status\nchrstatus=0x0046\n', seen)

    def test_a_fast_start_changes_one_part_at_a_time(self):
        self.falls(12000)
        self.start()
        self.assertEqual([row['with'] for row in self.rows('measured')], ['bare', 'radio', 'sound', 'card'])
        self.assertEqual((self.root / 'sys/bus/platform/drivers/mmc/unbind').read_text(), '11240000.mmc\n')

    def test_the_last_start_and_a_low_battery_end_in_power_off(self):
        self.plan('STARTS=2\n')
        self.start()
        self.start()
        self.assertEqual((len(self.calls('bin/busybox reboot')), len(self.calls('bin/busybox poweroff'))), (1, 1))
        self.put('data/logs/power-test/state', 'start=1\nwant=reboot\nstrays=0\noff_uv=0\n')
        self.put('sys/class/power_supply/BAT0/voltage_now', '3600500\n')
        self.start()
        self.assertEqual(len(self.calls('bin/busybox poweroff')), 2)

    def after_off(self, boot):
        self.put('data/logs/power-test/state', 'start=8\nwant=poweroff\nstrays=0\noff_uv=4000000\n')
        self.put('sys/firmware/y2_boot/metadata', boot)

    def test_a_start_by_the_power_key_ends_the_test(self):
        self.after_off(PRESSED)
        self.start()
        self.assertIn('It stayed off.', (self.root / 'run/y2/recovery-screen').read_text())
        self.start()
        self.assertEqual((self.calls('bin/busybox'), self.rows('start'), len(self.rows('after_off'))), ([], [], 1))

    def test_a_start_nobody_asked_for_goes_off_again_but_not_for_ever(self):
        self.after_off(WATCHDOG)
        for _ in range(3):
            self.start()
        self.assertEqual(len(self.calls('bin/busybox poweroff')), 2)
        self.assertIn('It came on 3 times!', (self.root / 'run/y2/recovery-screen').read_text())

    def test_a_finished_test_started_on_the_cable_begins_again_and_keeps_the_old_one(self):
        for number in ('1', '2'):
            self.put('data/logs/power-test/state', 'start=8\nwant=done\nstrays=0\noff_uv=0\n')
            self.put('data/logs/power-test/log.jsonl', number)
            self.put('sys/class/power_supply/y2-usb-presence/online', '1\n')
            self.start()
            self.assertEqual((self.logs.parent / f'power-test-{number}/log.jsonl').read_text(), number)
            self.assertIn('start=1\n', (self.logs / 'state').read_text())

    def test_nothing_is_measured_on_the_cable(self):
        self.put('sys/class/power_supply/y2-usb-presence/online', '1\n')
        self.start()
        self.assertEqual((self.rows('slept'), self.calls('bin/busybox')), ([], []))
        self.assertIn('then pull the cable.', (self.root / 'run/y2/recovery-screen').read_text())

    def test_a_low_battery_without_a_cable_is_switched_off(self):
        self.put('sys/class/power_supply/BAT0/voltage_now', '3900000\n')
        self.plan('ONCE=\n')
        self.start()
        self.assertEqual((self.rows('slept'), len(self.calls('bin/busybox poweroff'))), ([], 1))
        self.assertIn('start=0\nwant=\n', (self.logs / 'state').read_text())

    def test_a_cable_in_the_night_makes_the_start_again(self):
        self.falls(1000, 'echo 1 >sys/class/power_supply/y2-usb-presence/online')
        self.start()
        self.assertEqual(self.rows('measured'), [])
        self.assertIn('start=0\n', (self.logs / 'state').read_text())

    def test_a_sleep_that_fails_is_told_and_given_up(self):
        self.tool('enter', 'exit 1')
        self.start()
        self.assertEqual(len(self.rows('sleep_failed')), 3)
        self.assertEqual([row['why'] for row in self.rows('not_measured')], ['1'])
        self.assertEqual(len(self.calls('bin/busybox reboot')), 1)

    def test_each_sleep_has_the_kernels_backstop_and_only_the_sleep(self):
        self.put('sys/firmware/y2_pm/backstop_s', '0\n')
        self.falls(1000, 'cat sys/firmware/y2_pm/backstop_s >>backstops')
        self.start()
        self.assertEqual((self.root / 'backstops').read_text(), '30\n30\n')
        self.assertEqual((self.root / 'sys/firmware/y2_pm/backstop_s').read_text(), '0\n')

    def test_a_press_of_power_is_noted_and_the_rest_is_slept(self):
        self.falls(1000, f'[ -e {self.root}/woke ] || {{ : >{self.root}/woke; for_s=400; }}')
        self.start()
        self.assertEqual([row['for'] for row in self.rows('slept')], ['400', '800', '3600'])
        self.assertEqual(len(self.rows('measured')), 1)

    def test_it_writes_nothing_to_the_charger(self):
        code = [line for line in RUN.read_text().splitlines() if re.search(r'>\s*"?\$(BAT|P/sys/class/power_supply)', line)]
        self.assertEqual([line for line in code if 'watchdog_powers_off' not in line], [])

    def test_off_and_restart_go_the_platforms_way(self):
        """/sbin/poweroff asks a service that this image does not start (emulator, 2026-12-27)."""
        self.put('sys/class/power_supply/BAT0/watchdog_powers_off', '0\n')
        self.start()
        self.assertEqual((self.root / 'sys/class/power_supply/BAT0/watchdog_powers_off').read_text(), '0\n')
        self.put('data/logs/power-test/state', 'start=7\nwant=reboot\nstrays=0\noff_uv=0\n')
        self.start()
        self.assertEqual((self.root / 'sys/class/power_supply/BAT0/watchdog_powers_off').read_text(), '1\n')
        self.assertEqual(self.calls('bin/busybox'), ['bin/busybox reboot', 'bin/busybox poweroff'])
        self.assertNotIn('/sbin/', RUN.read_text().replace('/usr/sbin/', ''))


class Image(unittest.TestCase):
    def test_the_start_table_runs_the_test_alone(self):
        spec = importlib.util.spec_from_file_location('make_image', ROOT / 'tools/power-test/make-image.py')
        make = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(make)
        table = '::sysinit:/bin/mount -a\n' + make.STARTS + '\n' + make.STOPS + '\n::shutdown:/bin/umount -a -r\n'
        self.assertEqual(make.inittab(table), f'::sysinit:/bin/mount -a\n::once:{make.TARGET}\n::shutdown:/bin/umount -a -r\n')
        with self.assertRaises(SystemExit):
            make.inittab('::sysinit:/etc/init.d/rcS\n')


if __name__ == '__main__':
    unittest.main()
