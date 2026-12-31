"""Boot order: Reborn starts last behind a bounded readiness gate, every service is a
splash milestone, and the early-boot waits that cost seconds are gone. The shell
scripts run for real against fake file trees; no device is touched."""
from pathlib import Path
import json
import re
import shutil
import socket
import subprocess
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
OVERLAY = ROOT / 'buildroot/board/y2/production-overlay'
GATE = OVERLAY / 'usr/libexec/y2/boot-gate'
RCS = OVERLAY / 'etc/init.d/rcS'
SH = shutil.which('busybox') and ['busybox', 'sh'] or ['sh']


def rooted(text, root):
    """Point the script's absolute runtime paths at a scratch root."""
    for path in ('/etc/init.d', '/run', '/data', '/sys/devices', '/sys/class', '/dev/kmsg'):
        text = text.replace(path, str(root) + path)
    # The real file holds the latest milestone; the test copy keeps every one.
    return text.replace('> "$phase"', '>> "$phase"').replace('> ' + str(root) + '/run/reborn-splash/phase',
                                                              '>> ' + str(root) + '/run/reborn-splash/phase')


class Tree:
    def __init__(self):
        self.temp = tempfile.TemporaryDirectory(prefix='bo-')
        self.sockets = []
        self.root = Path(self.temp.name)
        for directory in ('run/y2/factory', 'run/reborn-splash', 'run/dbus', 'data/network', 'data/bluetooth',
                          'sys/devices/platform/18070000.connectivity', 'sys/class/net', 'sys/class/bluetooth',
                          'etc/init.d', 'dev'):
            (self.root / directory).mkdir(parents=True)
        (self.root / 'dev/kmsg').write_text('')

    def path(self, name):
        return self.root / name

    def socket(self, name):
        """A real listening UNIX socket: the gate tests for sockets, not files."""
        path = self.path(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        sock = socket.socket(socket.AF_UNIX)
        sock.bind(str(path))
        self.sockets.append(sock)

    sockets = []

    def put(self, name, text=''):
        path = self.path(name)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def script(self, source, name):
        path = self.root / name
        path.write_text(rooted(source.read_text(), self.root))
        path.chmod(0o755)
        return path

    def phases(self):
        try:
            return (self.root / 'run/reborn-splash/phase').read_text().split()
        except OSError:
            return []

    def phase(self):
        return (self.phases() or [''])[-1]


class BootOrder(unittest.TestCase):
    def setUp(self):
        self.tree = Tree()
        self.addCleanup(self.tree.temp.cleanup)

    def run_gate(self, stages, limit=20, radios=()):
        """Run the real gate while `stages` (delay, callable) bring the system up."""
        tree = self.tree
        for name in radios:
            tree.put(f'data/{name}/enabled', '1\n')
        sleeper = subprocess.Popen(['sleep', '60'])
        self.addCleanup(sleeper.kill)
        tree.put('run/y2/connectivity.pid', f'{sleeper.pid}\n')
        gate = tree.script(GATE, 'gate')
        def bring_up():
            for delay, action in stages:
                time.sleep(delay)
                action()
        helper = threading.Thread(target=bring_up)
        helper.start()
        started = time.monotonic()
        result = subprocess.run([*SH, str(gate), str(limit)], capture_output=True, text=True, timeout=60)
        elapsed = time.monotonic() - started
        helper.join()
        self.assertEqual(result.returncode, 0, result.stderr)
        return tree.phases(), elapsed

    # ---- order ---------------------------------------------------------------------------------------

    def test_the_session_is_installed_last_and_everything_else_runs_before_it(self):
        package = ROOT / 'buildroot/package/y2-session'
        self.assertIn('/etc/init.d/S90y2-session', (package / 'y2-session.mk').read_text())
        # Reborn's package installs Reborn, no part of the boot.
        self.assertNotRegex((ROOT / 'buildroot/package/reborn/reborn.mk').read_text(), 'init.d|libexec')
        numbers = [int(m.group(1)) for m in
                   (re.match(r'S(\d\d)', p.name) for p in (OVERLAY / 'etc/init.d').iterdir()) if m]
        self.assertLess(max(numbers), 90)
        script = (package / 'S90y2-session').read_text()
        self.assertLess(script.index('boot-gate'), script.index('start-stop-daemon -S'))
        # The platform's power-off and maintenance service names: platform/crates/y2-platform/src/
        # commands/boot_tests.rs.

    def test_rcs_runs_scripts_in_order_reports_milestones_and_keeps_a_trace(self):
        tree = self.tree
        order = tree.path('run/ran')
        for name in ('S01syslogd', 'S02y2-data', 'S03seedrng', 'S40bluetoothd', 'S42y2-readiness', 'S90y2-session'):
            script = tree.path('etc/init.d') / name
            script.write_text(f'#!/bin/sh\necho "$0 $1" >> {order}\n')
            script.chmod(0o755)
        (tree.path('etc/init.d') / 'S99dangling').symlink_to(tree.path('missing'))
        rcs = tree.script(RCS, 'etc/init.d/rcS')
        result = subprocess.run([*SH, str(rcs)], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        ran = [line.split()[0].rsplit('/', 1)[1] for line in order.read_text().splitlines()]
        self.assertEqual(ran, ['S01syslogd', 'S02y2-data', 'S03seedrng', 'S40bluetoothd', 'S42y2-readiness', 'S90y2-session'])
        trace = [json.loads(line) for line in tree.path('run/y2/boot-trace.jsonl').read_text().splitlines()]
        self.assertEqual([t['script'] for t in trace], ran)
        self.assertTrue(all(t['end_s'] >= t['start_s'] for t in trace))
        self.assertEqual([t['status'] for t in trace], [0] * len(ran))
        # The last reported service milestone is the last one with a name here.
        self.assertEqual(tree.phase(), 'rc_readiness')

    def test_a_failed_script_is_in_the_trace_and_the_rest_still_runs(self):
        for name, body in (('S01good', 'exit 0'), ('S02bad', 'exit 3'), ('S03bad.sh', 'exit 4'), ('S04killed', 'kill -9 $$'),
                           ('S05last', 'echo "$1" > %s' % self.tree.path('run/last'))):
            script = self.tree.path('etc/init.d') / name
            script.write_text('#!/bin/sh\n%s\n' % body)
            script.chmod(0o755)
        rcs = self.tree.script(RCS, 'etc/init.d/rcS')
        result = subprocess.run([*SH, str(rcs)], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        trace = [json.loads(line) for line in self.tree.path('run/y2/boot-trace.jsonl').read_text().splitlines()]
        self.assertEqual([(t['script'], t['status']) for t in trace],
                         [('S01good', 0), ('S02bad', 3), ('S03bad.sh', 4), ('S04killed', 137), ('S05last', 0)])
        self.assertEqual(self.tree.path('run/last').read_text(), 'start\n')

    def test_a_script_held_back_by_maintenance_is_marked(self):
        script = self.tree.path('etc/init.d') / 'S42held'
        script.write_text('#!/bin/sh\nexit 1\n')
        script.chmod(0o755)
        self.tree.put('data/system/platform/maintenance-pending', '')
        rcs = self.tree.script(RCS, 'etc/init.d/rcS')
        subprocess.run([*SH, str(rcs)], check=True, timeout=30)
        trace = json.loads(self.tree.path('run/y2/boot-trace.jsonl').read_text())
        self.assertEqual((trace['status'], trace['maintenance']), (1, True))

    # ---- saved data ----------------------------------------------------------------------------------

    def wifi_settings(self, before):
        """The Wi-Fi settings file after the data script's part for it ran."""
        name = 'data/network/wpa_supplicant.conf'
        if before is not None:
            self.tree.put(name, before)
        source = (OVERLAY / 'etc/init.d/S02y2-data').read_text()
        part = source[source.index('wifi=/data'):source.index('on_data chmod 600 /data/network/wpa_supplicant.conf')]
        script = self.tree.path('wifi-part')
        script.write_text('set -eu\nstuck=\numask 077\n' + rooted(part, self.tree.root))
        result = subprocess.run([*SH, str(script)], capture_output=True, text=True, timeout=30)
        self.assertEqual((result.returncode, result.stderr), (0, ''))
        self.assertFalse(self.tree.path(name + '.new').exists())
        return self.tree.path(name).read_text()

    def test_damaged_wifi_settings_are_repaired_and_whole_networks_kept(self):
        head = 'ctrl_interface=/run/wpa_supplicant\nupdate_config=1\ncountry=00\n'
        rooted_head = head.replace('/run', str(self.tree.root) + '/run')
        home = 'network={\n\tssid="Home \\ 1"\n\tpsk="a}b={"\n\tpriority=2\n}\n'
        cafe = 'network={\n\tssid="Caf'
        for name, before, after in (
                ('missing', None, rooted_head), ('empty', '', rooted_head), ('zeros', '\0' * 200, rooted_head),
                ('no head', home, rooted_head + home), ('cut', head + home + cafe, rooted_head + home),
                ('whole', head.replace('00', 'AT') + '\n' + home, head.replace('00', 'AT') + '\n' + home)):
            with self.subTest(name):
                self.tree.path('data/network/wpa_supplicant.conf').unlink(missing_ok=True)
                self.assertEqual(self.wifi_settings(before), after)

    # ---- gate ----------------------------------------------------------------------------------------

    def test_gate_reports_each_real_step_and_waits_for_what_reborn_needs(self):
        tree = self.tree
        stages = [
            (.15, lambda: tree.socket('run/y2/power.sock')),
            (.0, lambda: tree.put('run/y2/power.json', '{}\n')),
            (.0, lambda: tree.put('run/y2/network.json', '{}\n')),
            (.25, lambda: tree.socket('run/dbus/system_bus_socket')),
        ]
        seen, elapsed = self.run_gate(stages)
        self.assertEqual(seen, ['platform_ready', 'system_ready'])
        self.assertGreater(elapsed, .35, 'did not wait for the platform and the bus')
        self.assertLess(elapsed, 3, 'no fixed hold once everything is up')

    def test_enabled_radios_cost_no_wait(self):
        tree = self.tree
        tree.put('sys/devices/platform/18070000.connectivity/status', 'activated=0\n')
        def platform():
            tree.put('run/y2/power.json', '{}\n'); tree.put('run/y2/network.json', '{}\n')
            tree.socket('run/y2/power.sock'); tree.socket('run/dbus/system_bus_socket')
        seen, elapsed = self.run_gate([(.1, platform)], limit=6, radios=('network', 'bluetooth'))
        self.assertEqual(seen, ['platform_ready', 'system_ready'])
        self.assertLess(elapsed, 2, 'the player starts before the radios')

    def test_disabled_radios_cost_no_wait(self):
        tree = self.tree
        def platform():
            tree.put('run/y2/power.json', '{}\n'); tree.put('run/y2/network.json', '{}\n')
            tree.socket('run/y2/power.sock'); tree.socket('run/dbus/system_bus_socket')
        seen, elapsed = self.run_gate([(.1, platform)])
        self.assertEqual(seen, ['platform_ready', 'system_ready'])
        self.assertLess(elapsed, 2)

    def test_gate_never_blocks_boot_for_good(self):
        seen, elapsed = self.run_gate([], limit=1)
        self.assertEqual(seen[-1], 'system_ready')
        self.assertLess(elapsed, 3.5)
        self.assertNotIn('platform_ready', seen)

    # ---- early-boot waits ----------------------------------------------------------------------------

    def test_initramfs_credits_the_seed_before_anything_waits_for_randomness(self):
        init = (ROOT / 'initramfs/production/init').read_text()
        credit = init.index('seedrng --seed-dir=/newroot/data/system/entropy')
        self.assertLess(init.index('/newroot/data ||'), credit)
        self.assertLess(credit, init.index('y2_stage root_data_mounted'))
        self.assertLess(credit, init.index('exec switch_root'))
        # The same per-device seed directory the installed system uses.
        self.assertIn('--seed-dir=/data/system/entropy',
                      (ROOT / 'buildroot/board/y2/post-build-production.sh').read_text())

    def test_storage_discovery_polls_in_small_steps(self):
        init = (ROOT / 'initramfs/production/init').read_text()
        loop = init[init.index('# Allow asynchronous controller discovery'):init.index('rescue s1 "missing Y2DATA: ')]
        self.assertIn('sleep 0.05', loop)
        self.assertNotIn('sleep 1\n', loop)
        # F23 (report 5497435a): data alone no longer ends the wait at once, and the root is
        # probed again before a boot rescues for a missing root.
        self.assertIn('[ -n "$datadev" ] && [ -n "$rootdev" ] && break', loop)
        tail = init[init.index('rescue s1 "missing Y2DATA: '):init.index('rescue s1 "missing Y2ROOT: ')]
        self.assertEqual(tail.count('y2_find_partition Y2ROOT'), 1)

    def test_storage_discovery_ends_by_the_clock_however_long_a_look_takes(self):
        # A look starts dozens of programs: 800 of them took many minutes with "Preparing storage" on the screen.
        init = (ROOT / 'initramfs/production/init').read_text()
        loop = init[init.index('# Allow asynchronous controller discovery'):init.index('[ -n "$datadev" ] ||\n')]
        self.assertTrue(loop.rstrip().endswith('done'))
        for look in (5, 40, 150):  # hundredths of a second
            for there, least, most in (('', 39, 47), ('Y2DATA', 1, 7), ('Y2ROOT', 39, 47), ('Y2ROOT Y2DATA', 0, 4)):
                with self.subTest(look=look, there=there), tempfile.TemporaryDirectory() as p:
                    Path(p, 'uptime').write_text('7.90 1.00\n')
                    script = '''
tick() { read -r t _ <%s/uptime; t=$((${t%%.*} * 100 + 1${t#*.} - 100 + $1)); printf '%%d.%%02d 1.00\\n' $((t / 100)) $((t %% 100)) >%s/uptime; }
sleep() { tick 5; }
y2_find_partition() { tick %d; case " %s " in *" $1 "*) echo /dev/$1 ;; *) return 1 ;; esac; }
''' % (p, p, look, there) + loop.replace('/proc/uptime', p + '/uptime').replace('/dev/tty0', p + '/tty0') + '''
echo "$rootdev $datadev"'''
                    result = subprocess.run(['sh', '-c', script], capture_output=True, text=True, timeout=50)
                    self.assertEqual(result.stdout.split(), ['/dev/' + name for name in there.split()], result.stderr)
                    took = float(Path(p, 'uptime').read_text().split()[0]) - 7.9
                    self.assertTrue(least <= took <= most, 'took %.1f s' % took)
                    self.assertEqual(Path(p, 'tty0').exists(), most > 40)

    def test_the_recoverys_storage_discovery_ends_by_the_clock_too(self):
        recovery = (ROOT / 'initramfs/production/recovery.sh').read_text()
        loop = recovery[recovery.index('recovery_step storage_discovery\n'):recovery.index('recovery_step data_check\n')]
        for look in (5, 40, 150):  # hundredths of a second
            for appears in (0, 20, 1000):  # seconds after the search began
                with self.subTest(look=look, appears=appears), tempfile.TemporaryDirectory() as p:
                    Path(p, 'uptime').write_text('7.90 1.00\n')
                    script = '''
tick() { read -r t _ <%s/uptime; t=$((${t%%.*} * 100 + 1${t#*.} - 100 + $1)); printf '%%d.%%02d 1.00\\n' $((t / 100)) $((t %% 100)) >%s/uptime; }
sleep() { tick 5; }
recovery_step() { :; }
recovery_stuck() { echo "$1"; exit; }
y2_find_partition() { tick %d; [ "$t" -lt %d ] || echo /dev/$1; }
''' % (p, p, look, 790 + appears * 100) + loop.replace('/proc/uptime', p + '/uptime') + '''
echo "$datadev"'''
                    result = subprocess.run(['sh', '-c', script], capture_output=True, text=True, timeout=50)
                    found = appears < 1000
                    self.assertEqual(result.stdout.strip(), '/dev/Y2DATA' if found else 'Storage not found', result.stderr)
                    took = float(Path(p, 'uptime').read_text().split()[0]) - 7.9
                    self.assertTrue(appears <= took <= appears + 3 if found else 39 <= took <= 47, 'took %.1f s' % took)

    def test_a_chip_that_appears_late_is_still_found(self):
        init = (ROOT / 'initramfs/production/init').read_text()
        loop = init[init.index('# Allow asynchronous controller discovery'):init.index('[ -n "$datadev" ] ||\n')]
        for look in (5, 150):
            for appears in (2, 35, 39, 40):  # seconds after the search began; at 40 the last look finds it
                with self.subTest(look=look, appears=appears), tempfile.TemporaryDirectory() as p:
                    Path(p, 'uptime').write_text('7.00 1.00\n')
                    script = '''
tick() { read -r t _ <%s/uptime; t=$((${t%%.*} * 100 + 1${t#*.} - 100 + $1)); printf '%%d.%%02d 1.00\\n' $((t / 100)) $((t %% 100)) >%s/uptime; }
sleep() { tick 5; }
y2_find_partition() { [ "${t:-0}" -ge %d ] && there=1 || there=; tick %d; [ -z "$there" ] || echo /dev/$1; }
''' % (p, p, 700 + appears * 100, look) + loop.replace('/proc/uptime', p + '/uptime').replace('/dev/tty0', p + '/tty0').replace(
                        'y2_find_partition Y2', 'read -r t _ <%s/uptime; t=$((${t%%.*} * 100 + 1${t#*.} - 100)); y2_find_partition Y2' % p) + '''
echo "$rootdev $datadev"'''
                    result = subprocess.run(['sh', '-c', script], capture_output=True, text=True, timeout=50)
                    self.assertEqual(result.stdout.split(), ['/dev/Y2ROOT', '/dev/Y2DATA'], result.stderr)


class LastStop(unittest.TestCase):
    """S00y2-runtime is the last script rcK stops, right before init unmounts."""
    FOLDER = ROOT / 'buildroot/board/y2/overlay/etc/init.d'

    def run_it(self, action, platform):
        """Exit code, output, the log and the programs that ran."""
        with tempfile.TemporaryDirectory(prefix='ls-') as p:
            root = Path(p)
            for name in ('bin', 'sbin', 'run', 'dev'):
                (root / name).mkdir()
            (root / 'dev/kmsg').write_text('')
            tools = {'bin/mount': 'echo mount >>%s/ran' % p, 'bin/chmod': 'echo chmod >>%s/ran' % p}
            if platform is not None:
                tools['sbin/y2-platform'] = 'echo "$@" >>%s/ran\n%s' % (p, platform)
            for name, body in tools.items():
                (root / name).write_text('#!/bin/sh\n%s\n' % body)
                (root / name).chmod(0o755)
            text = (self.FOLDER / 'S00y2-runtime').read_text()
            text = text.replace('/usr/sbin/', p + '/sbin/').replace('/dev/kmsg', p + '/dev/kmsg').replace(' /run', ' %s/run' % p)
            result = subprocess.run([*SH, '-c', text, 'S00y2-runtime', action], capture_output=True, text=True, timeout=20,
                                    env={'PATH': '%s/bin:/usr/bin:/bin' % p})
            ran = (root / 'ran').read_text().splitlines() if (root / 'ran').exists() else []
            return result.returncode, result.stdout + result.stderr, (root / 'dev/kmsg').read_text(), ran

    def test_it_is_the_last_to_stop(self):
        names = [p.name for folder in (self.FOLDER, OVERLAY / 'etc/init.d') for p in folder.glob('S??*')]
        self.assertEqual(min(names), 'S00y2-runtime')

    def test_stop_ends_who_keeps_the_volumes_busy_and_logs_the_line(self):
        self.assertEqual(self.run_it('stop', 'echo "volumes-release: ended sh (5)"'),
                         (0, '', 'volumes-release: ended sh (5)\n', ['volumes-release']))

    def test_stop_never_fails(self):
        for platform in ('exit 1', 'echo no >&2; exit 2', 'kill -9 $$'):
            with self.subTest(platform=platform):
                self.assertEqual(self.run_it('stop', platform)[0], 0)

    def test_stop_without_the_platform_service_does_nothing(self):
        self.assertEqual(self.run_it('stop', None), (0, '', '', []))

    def test_start_mounts_and_ends_nobody(self):
        self.assertEqual(self.run_it('start', 'exit 1'), (0, '', '', ['mount', 'chmod', 'mount']))
        self.assertEqual(self.run_it('restart', 'exit 1'), (0, '', '', []))


if __name__ == '__main__':
    unittest.main()
