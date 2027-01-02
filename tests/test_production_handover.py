"""Execute production PID1 control flow with file-backed roots and mock mounts.

Hardware, mounts, fsck and exec targets are replaced at the host boundary. The
actual ordering and production gates are exercised without a privileged mount.
"""
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[1]


class Handover(unittest.TestCase):
    def exercise(self, failure='', cmdline='', ram=None):
        with tempfile.TemporaryDirectory() as directory:
            p=Path(directory)
            for d in ('sbin','bin','dev','proc','sys','run','tmp','newroot/etc/y2linux',
                      'newroot/sbin','newroot/data','newdata','sys/kernel/debug','sys/firmware/y2_boot'):
                (p/d).mkdir(parents=True,exist_ok=True)
            (p/'newroot/etc/y2linux/layout-version').write_text('1\n')
            (p/'newroot/etc/y2linux/platform-contract').write_text('y2-platform-v1\n')
            (p/'newdata/.y2data-schema').write_text('2\n' if failure=='schema' else '1\n')
            (p/'newroot/sbin/init').write_text('#!/bin/sh\nexit 0\n');(p/'newroot/sbin/init').chmod(0o755)
            (p/'proc/cmdline').write_text(cmdline)
            (p/'proc/sys/kernel').mkdir(parents=True)
            (p/'proc/sys/kernel/panic').write_text('0\n')
            (p/'sys/firmware/y2_boot/normal_boot').write_text('0\n')
            (p/'display.ko').write_bytes(b'module fixture')
            (p/'boot-modules/fixture/kernel').mkdir(parents=True)
            (p/'boot-modules/fixture/kernel/g_ncm.ko').write_bytes(b'NCM fixture')
            (p/'boot-modules/fixture/modules.dep').write_text('kernel/g_ncm.ko: kernel/usb_f_ncm.ko\n')
            if ram is not None:   # what the start before left in the log in RAM
                (p/'sys/fs/pstore').mkdir(parents=True)
                (p/'sys/fs/pstore/pmsg-ramoops-0').write_text(ram)
                (p/'dev/pmsg0').write_text('')
            if failure=='modules': (p/'run/y2').mkdir();(p/'run/y2/modules').write_text('')
            (p/'newdata/updates').mkdir()
            if failure.startswith('update-') or cmdline.endswith('y2.recovery=1'):
                (p/'newdata/updates/state.json').write_text('{"schema":2,"state":"PendingHealth"}')
            if failure in ('poweroff-mode', 'update-recover-off'):
                (p/'newdata/updates/restart.json').write_text('{"mode": "poweroff"}')
            script=(ROOT/'initramfs/production/init').read_text()
            # Replace the terminal rescue loop with a finite test exit, keeping
            # every call site and root handover branch as production implements it.
            start=script.index('rescue() {');end=script.index('\ncase ',start)
            script=script[:start]+"rescue() { echo \"RESCUE $*\" >> \"$LEDGER\"; exit 99; }\n"+script[end:]
            paths=lambda text:re.sub(r'(?<![A-Za-z0-9_./])/(?:sbin|bin|dev|proc|sys|run|tmp|newroot|newdata|oldroot|boot-modules|display\.ko)(?=[/\s"\']|$)',
                                     lambda m:str(p)+m.group(),text)
            script=paths(script)
            self.assertIn('-lt 40 ]',script);script=script.replace('-lt 40 ]','-lt 1 ]')
            script=script.replace(str(p)+'/proc/uptime','/proc/uptime')  # a clock that runs
            # The recovery image's script, with its two endless PID1 loops made finite.
            recovery=(ROOT/'initramfs/production/recovery.sh').read_text()
            recovery=recovery.replace('while :; do sleep 60; done','exit 98')
            start=recovery.index('    while :; do\n        /bin/busybox sh');end=recovery.index('    done\n',start)+9
            recovery=recovery[:start]+'    exit 97\n'+recovery[end:]
            (p/'sbin/y2-recovery').write_text(paths(recovery))
            script=re.sub(r'^export PATH=.*$',f'export PATH={p}/bin:{p}/sbin:/usr/bin:/bin',script,flags=re.M)
            script=script.replace('exec switch_root ',f'exec {p}/bin/switch_root ')
            # The fake mount command records ordering and can inject handover failure.
            wrapper='''#!/bin/sh
name=${0##*/}
echo "$name $*" >> "$LEDGER"
case "$name" in
mount) case "$FAILURE:$*" in
  move:'--move '*'/sys '*) exit 1;;
esac;;
e2fsck) [ "$FAILURE" != fsck ] || exit 4;;
y2-offline-charge) [ "$FAILURE" != boot-metadata ] || exit 2;;
y2-update-core)
  case "$1:$FAILURE" in
  boot-needed:*) exit 0;;
  tries:tries-*) [ -n "$2" ] || echo "${FAILURE#tries-}";;
  tries:*) [ -n "$2" ] || echo 1;;
  boot-check:update-recover*) exit 20;;
  boot-check:update-attention) exit 11;;
  boot-check:*) exit 10;;
  recovery:recovery-low) echo '{"outcome":"needs_power","state":"RollbackPending"}'; exit 1;;
  recovery:recovery-stuck) echo '{"outcome":"rescue_required"}'; exit 1;;
  recovery:*) echo '{"outcome":"installed","state":"PendingHealth"}';;
  esac;;
poweroff) [ "$FAILURE" != poweroff-fails ] || exit 1;;
reboot) :;;
switch_root) [ "$FAILURE" != exec ] || exit 1; echo 'BUILDROOT INIT' >> "$LEDGER";;
esac
exit 0
'''
            for name in ('mount','umount','mknod','sleep','chroot','switch_root','e2fsck',
                         'y2-platform-start','y2-offline-charge','y2-abi-check','y2-usb-status','y2-status','y2-update-core',
                         'poweroff','reboot'):
                target=p/('sbin' if name.startswith('y2-') or name=='e2fsck' else 'bin')/name
                target.write_text('#!/nonexistent-interpreter\n' if name=='switch_root' and failure=='exec' else wrapper)
                target.chmod(0o755)
            (p/'sbin/y2-storage').write_text('''y2_find_partition() {
 [ "$FAILURE" != missing ] || return 1
 case "$1" in Y2ROOT) echo /dev/mmcblk0p5;; Y2DATA) echo /dev/mmcblk0p7;; esac
}
y2_partition_problem() { echo 'named userdata'; }
''')
            ledger=p/'ledger'
            build=Path(os.environ.get('Y2_ARTIFACT_TEST_ROOT','/nonexistent'))
            if (build/'buildroot/target/bin/busybox').exists() and shutil.which('qemu-arm'):
                shell=['qemu-arm','-cpu','cortex-a7','-L',str(build/'buildroot/target'),
                       str(build/'buildroot/target/bin/busybox'),'sh']
            elif shutil.which('busybox'):
                shell=['busybox','sh']
            else:
                shell=[str(ROOT/'.cache/environment/lib/ld-musl-x86_64.so.1'),
                       str(ROOT/'.cache/environment/bin/busybox'),'sh']
            result=subprocess.run(shell+['-c',script],env=os.environ|{'LEDGER':str(ledger),'FAILURE':failure},
                                  text=True,capture_output=True,timeout=60)
            if failure!='modules': self.assertEqual((p/'run/y2/modules/fixture/kernel/g_ncm.ko').read_bytes(), b'NCM fixture')
            events=ledger.read_text().replace(str(p),'')
            log=(p/'dev/kmsg').read_text() if (p/'dev/kmsg').exists() else ''
            self.panic=(p/'proc/sys/kernel/panic').read_text()
            return result,events,log

    def test_no_sd_root_data_mounts_then_switch_root(self):
        result,events,log=self.exercise()
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertIn('switching to Buildroot',log)
        sequence=['y2-offline-charge', 'mount -t ext4 -o ro,noload,errors=remount-ro /dev/mmcblk0p7 /newdata',
                  'umount /newdata', 'mount -t ext4 -o ro,noload,errors=remount-ro /dev/mmcblk0p5 /newroot',
                  'e2fsck -p /dev/mmcblk0p5','e2fsck -p /dev/mmcblk0p7',
                  'mount -t ext4 -o rw,errors=continue /dev/mmcblk0p5 /newroot',
                  'mount -t ext4 -o rw,nosuid,nodev,errors=continue /dev/mmcblk0p7 /newroot/data',
                  'mount --bind /run/y2/modules /newroot/lib/modules',
                  'mount --move /proc /newroot/proc','mount --move /sys /newroot/sys',
                  'mount --move /run /newroot/run','mount --move /tmp /newroot/tmp',
                  'mount --move /dev /newroot/dev',
                  'switch_root -c /dev/console /newroot /sbin/init','BUILDROOT INIT']
        positions=[events.index(event) for event in sequence]
        self.assertEqual(positions,sorted(positions))
        self.assertNotIn('mmcblk1',events)

    def test_no_value_in_a_superblock_stops_the_start(self):
        # Left out, a mount takes what to do after an error from the superblock, a panic too.
        for name in ('init', 'recovery.sh'):
            lines=[line for line in (ROOT/'initramfs/production'/name).read_text().splitlines() if 'mount -t ext4' in line]
            self.assertGreater(len(lines), 1)
            for line in lines:
                self.assertRegex(line, r'mount -t ext4 -o \S*errors=(continue|remount-ro) ', name)

    def test_missing_identity_schema_and_fsck_stay_in_rescue(self):
        for failure in ('missing','schema','fsck','boot-metadata'):
            with self.subTest(failure=failure):
                result,events,_=self.exercise(failure)
                self.assertEqual(result.returncode,99,result.stderr)
                self.assertIn('RESCUE ',events)
                self.assertNotIn('switch_root ',events)
                self.assertNotIn('mount -t ext4 -o rw',events)
                if failure == 'boot-metadata': self.assertNotIn('mount -t ext4',events)

    def test_modules_that_cannot_be_copied_end_in_rescue(self):
        result,events,_=self.exercise('modules')
        self.assertEqual(result.returncode,99,result.stderr)
        self.assertIn('RESCUE b1 kernel modules not copied',events)
        self.assertIn('y2-offline-charge',events)
        self.assertNotIn('mount -t ext4',events)

    def test_unfinished_update_is_decided_before_the_root_is_trusted(self):
        # OTA-35: the rescue never installs; it lets a new system start, routes
        # an unfinished one to the recovery image (power off) or stays in RAM.
        result, events, _ = self.exercise('update-continue')
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertLess(events.index('e2fsck -p /dev/mmcblk0p7'),events.index('y2-update-core boot-check'))
        self.assertLess(events.index('y2-update-core boot-check'),events.index('mount -t ext4 -o ro,noload,errors=remount-ro /dev/mmcblk0p5 /newroot'))
        self.assertIn('BUILDROOT INIT',events)
        result, events, _ = self.exercise('update-recover')
        self.assertEqual(result.returncode,99,result.stderr)
        self.assertIn('reboot -f',events)
        self.assertNotIn('poweroff',events)
        self.assertNotIn('mount -t ext4 -o ro,noload,errors=remount-ro /dev/mmcblk0p5',events)
        # The owner's switch (restart.json) turns off, as after an install.
        _, off, _ = self.exercise('update-recover-off')
        self.assertIn('poweroff -f',off)
        self.assertNotIn('reboot',off)
        self.assertNotIn('switch_root ',events)
        result, events, _ = self.exercise('update-attention')
        self.assertEqual(result.returncode,99,result.stderr)
        self.assertNotIn('mount -t ext4 -o rw,errors=continue /dev/mmcblk0p5',events)
        self.assertNotIn('poweroff',events)

    def trial(self, during, seconds=300, health=True, before=''):
        """What the guard of a new system's start writes to the watchdog; a 5 s wait takes 10 ms here."""
        init = (ROOT/'initramfs/production/init').read_text()
        guard = re.search(r'^trial_watchdog\(\) \{\n.*?^\}$', init, re.M | re.S).group()
        self.assertEqual(guard.count('-t 5 '), 2)
        self.assertIn(f'-ge {seconds} ]', guard)
        with tempfile.TemporaryDirectory() as directory:
            p = Path(directory)
            (p/'boot-stages.jsonl').write_text('{"stage":"rescue_update","monotonic_s":4.0}\n')
            if health: (p/'health-debug.json').write_text('{}')
            for old, new in (('/run/y2', directory), ('/dev/watchdog', directory + '/watchdog'),
                             ('/dev/kmsg', directory + '/kmsg'), ('-t 5 ', '-t 0.01 ')):
                guard = guard.replace(old, new)
            script = f'cd {directory}\n{before}\n{guard}\ntrial_watchdog & guard=$!\n{during}\nkill $guard 2>/dev/null; :'
            subprocess.run(['busybox', 'sh', '-c', script], check=True, timeout=60)
            return tuple((p/f).read_text() if (p/f).is_file() else None for f in ('watchdog', 'kmsg'))

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_a_new_system_is_watched_only_until_it_is_confirmed(self):
        fed, log = self.trial('sleep 0.3; rm health-debug.json; wait $guard')
        self.assertRegex(fed, r'^\.{3,}V$')
        self.assertEqual(log, '')

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_a_start_that_stands_still_starves_the_watchdog(self):
        fed, log = self.trial('sleep 2')
        self.assertEqual(fed, '.' * 60)
        self.assertIn('nothing new for 300 s after "rescue_update"', log)

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_a_restart_or_power_off_gets_the_watchdog_at_once(self):
        # y2-platform arms it for the shutdown (F39); /dev/watchdog has one opener.
        fed, log = self.trial('sleep 0.3; echo >trial-pause; wait $guard')
        self.assertRegex(fed, r'^\.{2,}V$')
        self.assertEqual(log, '')
        self.assertEqual(self.trial('sleep 2; echo >trial-pause; wait $guard')[0], '.' * 60 + 'V')

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_a_guard_that_cannot_start_leaves_the_watchdog_alone(self):
        # Closed without V it would reset the player 31 s later (test_watchdog_keepalive).
        for broken in ('mkdir kmsg', 'mkdir trial-pause'):
            self.assertIsNone(self.trial('wait $guard', before=broken)[0], broken)

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_only_a_new_stage_is_progress_not_the_same_one_again(self):
        line = 'echo "{\\"stage\\":\\"%s\\",\\"monotonic_s\\":$n}" >> boot-stages.jsonl'
        again = 'n=0; while [ $n -lt 40 ]; do n=$((n+1)); %s; sleep 0.05; done' % line
        self.assertEqual(self.trial(again % 'application_ready')[0].rstrip('.'), '')
        self.assertIn('after "application_ready"', self.trial(again % 'application_ready')[1])
        self.assertEqual(self.trial(again % 'step$n')[1], '')
        # The health check's beginning counts once.
        self.assertIn('after "rescue_update" health', self.trial('sleep 0.2; echo > update-health.json; sleep 2')[1])

    @unittest.skipUnless(shutil.which('busybox'), 'needs busybox')
    def test_a_restart_put_off_is_no_hang_until_nobody_puts_it_off_any_more(self):
        wait = ('n=0; while [ $n -lt 40 ]; do n=$((n+1)); echo "{\\"monotonic_s\\":$n}" > wait.new; '
                'mv wait.new update-wait.json; sleep 0.05; done')
        self.assertEqual(self.trial(wait)[1], '')
        self.assertIn('nothing new for 300 s', self.trial(wait + '; sleep 2')[1])

    def test_the_watch_begins_with_a_counted_start_and_ends_no_other_way(self):
        init = (ROOT/'initramfs/production/init').read_text()
        self.assertEqual(init.count('trial_watchdog &'), 1)
        counted = init[init.index('        10)\n            # First boots'):]
        self.assertLess(counted.index('/run/y2/health-debug.json'), counted.index('trial_watchdog &'))
        self.assertLess(counted.index('trial_watchdog &'), counted.index(';;'))

    def test_recovery_image_installs_and_restarts_without_starting_the_system(self):
        # OTA-46: restart into the new system by default.
        result, events, log = self.exercise(cmdline='rdinit=/init y2.recovery=1')
        self.assertEqual(result.returncode,98,result.stderr)
        sequence=['y2-platform-start','e2fsck -p /dev/mmcblk0p7','mount -t ext4 -o rw,nosuid,nodev,errors=continue /dev/mmcblk0p7 /newdata',
                  'y2-update-core recovery','umount /newdata','reboot -f']
        positions=[events.index(event) for event in sequence]
        self.assertEqual(positions,sorted(positions))
        for absent in ('y2-offline-charge','switch_root','y2-abi-check'):
            self.assertNotIn(absent,events)
        # RELEASE-49: the old root is only read (its radio firmware kept on
        # Y2DATA) and released before the install writes it.
        self.assertEqual([l for l in events.splitlines() if 'mmcblk0p5' in l],
                         ['mount -t ext4 -o ro,noload,errors=remount-ro /dev/mmcblk0p5 /oldroot'])
        self.assertLess(events.index('umount /oldroot'),events.index('y2-update-core recovery'))
        self.assertNotIn('poweroff',events.split('reboot -f')[0])
        # The owner's override turns off instead; Power starts the new system.
        result, events, log = self.exercise('poweroff-mode', cmdline='rdinit=/init y2.recovery=1')
        self.assertEqual(result.returncode,98,result.stderr)
        self.assertIn('poweroff -f',events)
        self.assertNotIn('reboot',events)
        self.assertIn('power off',log)   # the fixture kmsg keeps the last line only
        # A low battery without charger always turns off: a restart would loop.
        script=(ROOT/'initramfs/production/recovery.sh').read_text()
        self.assertRegex(script, r"charger_online \|\| \{[^}]*recovery_restart=; recovery_off 10; \}")
        result, events, log = self.exercise('recovery-low', cmdline='rdinit=/init y2.recovery=1')
        self.assertEqual(events.count('y2-update-core recovery'), 1)
        self.assertGreaterEqual(events.count('sleep 2\n'), 300)
        self.assertIn('poweroff -f', events)
        self.assertNotIn('reboot', events)
        # F34: the SoC watchdog is fed only while the installer runs and reports progress; a frozen
        # install restarts like a press of Power instead of staying on "Step 1 of 4" for hours.
        loop = script[script.index('while :; do\n    recovery_watchdog_start'):]
        self.assertLess(loop.index('recovery_watchdog_start'), loop.index('/sbin/y2-update-core recovery'))
        self.assertLess(loop.index('/sbin/y2-update-core recovery'), loop.index('recovery_watchdog_stop'))
        self.assertNotIn('echo 7 > /proc/sys/kernel/printk', script)
        self.assertLess(loop.index('recovery_watchdog_stop'), loop.index('until charger_online'))
        keeper = script[script.index('recovery_watchdog_start() {'):script.index('recovery_watchdog_stop() {')]
        self.assertIn('if [ "$still" -ge "$2" ]; then', keeper)
        self.assertIn('printf V >&3', keeper)   # magic close: a normal stop disarms it
        self.assertIn('recovery_watchdog_start /run/y2/recovery-progress 120', loop)
        # F34 gap (report 5497435a): a run froze after "init recovery", before the installer. The
        # watchdog runs from the first step; the installer's own keeper replaces it (one opener of
        # /dev/watchdog), and a stuck screen waits for a person without restarts behind it.
        early = script[script.index('y2_stage recovery\n'):script.index('while :; do\n    recovery_watchdog_start')]
        self.assertIn('recovery_watchdog_start /run/y2/recovery-step 300', early)
        self.assertLess(early.index('recovery_watchdog_start'), early.index('y2_find_partition Y2DATA'))
        self.assertLess(early.index('e2fsck -p'), early.index('recovery_watchdog_stop'))
        for step in ('storage_discovery', 'data_check', 'data_mount', 'radio_firmware'):
            self.assertIn('recovery_step ' + step, early)
        stuck_fn = script[script.index('recovery_stuck() {'):]
        self.assertLess(stuck_fn.index('recovery_watchdog_stop'), stuck_fn.index('recovery_screen'))
        self.assertIn('recovery_keep_previous_boot', script)
        # F23: the UI stops and the light goes out before reboot(2)/poweroff, as in a normal restart.
        off = script[script.index('recovery_off() {'):script.index('\n}\n', script.index('recovery_off() {'))]
        self.assertLess(off.index('recovery_display_off'), off.index('reboot -f'))
        self.assertIn('/sbin/y2-recovery-ui & recovery_ui=$!', script)
        result, events, log = self.exercise('recovery-stuck', cmdline='rdinit=/init y2.recovery=1')
        self.assertEqual(result.returncode,97,result.stderr)
        self.assertNotIn('reboot',events)
        # B8: stuck on battery, the player stays on for ten minutes (300 polls
        # of 2 s without a charger), then turns off; the request stays set.
        stuck = events.split('y2-update-core recovery')[1]
        self.assertEqual(stuck.split('poweroff -f')[0].count('sleep 2'), 300)
        self.assertTrue(stuck.rstrip().endswith('poweroff -f'))
        self.assertIn('power off', log)   # the fixture kmsg keeps the last line only
        # With a charger connected the count starts again: it never turns off.
        self.assertIn('if charger_online; then idle=0; else idle=$((idle+1)); fi', script)

    RECOVERY = 'rdinit=/init y2.recovery=1'

    def test_a_recovery_that_never_ends_is_tried_three_times(self):
        result, events, _ = self.exercise('tries-3', self.RECOVERY)
        self.assertEqual(result.returncode, 98, result.stderr)
        self.assertLess(events.index('y2-update-core tries'), events.index('e2fsck -p'))
        self.assertIn('y2-update-core recovery\n', events)
        # The fourth start touches no file system: a screen, and after ten minutes on battery off.
        result, events, _ = self.exercise('tries-4', self.RECOVERY)
        self.assertEqual(result.returncode, 97, result.stderr)
        for never in ('e2fsck', 'mount -t ext4', 'y2-update-core recovery\n', 'reboot'):
            self.assertNotIn(never, events)
        self.assertEqual(events.split('poweroff -f')[0].count('sleep 2\n'), 300)
        # Power shows the screen again, it does not begin three more tries.
        self.assertIn('y2-update-core tries 3\n', events)
        self.assertTrue(events.rstrip().endswith('poweroff -f'))

    def test_a_player_that_freezes_on_that_screen_too_goes_off_at_once(self):
        result, events, _ = self.exercise('tries-7', self.RECOVERY)
        self.assertEqual(result.returncode, 98, result.stderr)
        self.assertNotIn('sleep 2\n', events)
        self.assertIn('y2-update-core tries 3\n', events)
        self.assertIn('poweroff -f', events)
        self.assertNotIn('reboot', events)

    def test_an_end_that_a_person_sees_begins_at_one_again(self):
        for failure in ('recovery-low', 'recovery-stuck'):
            _, events, _ = self.exercise(failure, self.RECOVERY)
            self.assertIn('y2-update-core tries 0\n', events, failure)

    def test_starts_that_froze_before_the_storage_are_counted_in_ram(self):
        tries = '3 init recovery\nrecovery try 2\nrecovery step start\nrecovery try 3\n'
        result, events, _ = self.exercise('', self.RECOVERY, ram=tries)
        self.assertEqual(result.returncode, 97, result.stderr)
        self.assertNotIn('y2-update-core tries', events)
        self.assertNotIn('mount -t ext4', events)
        self.assertIn('poweroff -f', events)
        for before in ('', '9 init root_complete\n', tries.replace('try 3', 'try 0'), tries.replace('try 3', 'try 1')):
            result, events, _ = self.exercise('', self.RECOVERY, ram=before)
            self.assertEqual(result.returncode, 98, result.stderr)
            self.assertIn('y2-update-core recovery\n', events, before)

    def test_a_hang_too_early_to_be_counted_turns_off(self):
        script = (ROOT/'initramfs/production/recovery.sh').read_text()
        body = script[script.index('recovery_watchdog_start() {'):script.index('recovery_watchdog_stop() {')]
        body = body.replace('while :; do sleep 60; done', 'echo starved; exit 0').replace('[ -c /dev/watchdog ]', 'true')
        for step, ram, off in (('start', '', True), ('storage_discovery', '', True), ('count', '', True),
                               ('start', '2', False), ('data_check', '', False), ('radio_firmware', '', False)):
            with self.subTest(step=step, ram=ram), tempfile.TemporaryDirectory() as directory:
                p = Path(directory)
                (p/'step').write_text(step + '\n')
                text = re.sub(r'/(?:dev|run/y2)/', f'{p}/', body)
                text = (f'recovery_ram={ram}; sleep() {{ :; }}; sync() {{ :; }}; recovery_screen() {{ echo "$1"; }}\n'
                        f'recovery_display_off() {{ :; }}; poweroff() {{ echo off; exit 0; }}\n{text}\n'
                        f'recovery_watchdog_start {p}/step 300; wait')
                said = subprocess.run(['busybox', 'sh', '-c', text.replace('/bin/busybox', 'busybox')],
                                      capture_output=True, text=True, timeout=60)
                self.assertEqual(said.stdout.split('\n')[-2], 'off' if off else 'starved', said.stderr)

    def test_power_and_only_power_tries_again(self):
        script = (ROOT/'initramfs/production/recovery.sh').read_text()
        body = script[script.index('recovery_power_key() {'):script.index('\n}\n', script.index('recovery_power_key() {'))+3]
        def event(kind, code, value):
            return struct.pack('<IIHHi', 7, 8, kind, code, value)
        for name, events, again in (
                ('released', [event(1, 116, 0), event(0, 0, 0), event(1, 116, 2)], False),
                ('another button', [event(1, 28, 1), event(0, 0, 0)], False),
                ('pressed', [event(1, 116, 0), event(0, 0, 0), event(1, 116, 1), event(0, 0, 0)], True)):
            with self.subTest(name), tempfile.TemporaryDirectory() as directory:
                (Path(directory)/'event0').write_bytes(b''.join(events))
                (Path(directory)/'event1').write_bytes(b'')
                text = body.replace('/dev/input', directory).replace('/bin/busybox', 'busybox')
                text = ('recovery_log() { :; }; recovery_screen() { :; }\n'
                        'recovery_off() { echo "again=$recovery_again restart=$recovery_restart"; exit 0; }\n'
                        f'recovery_again=1\n{text}\nrecovery_power_key; wait')
                said = subprocess.run(['busybox', 'sh', '-c', text], capture_output=True, text=True, timeout=60)
                self.assertEqual(said.stdout, 'again= restart=1\n' if again else '', said.stderr)

    def test_recovery_screen_lines_fit_its_28_columns(self):
        # #55: the screen cuts every line after 28 characters ("This takes less than a minut").
        ui = (ROOT/'tools/update/recovery-ui.c').read_text()
        columns = int(re.search(r'#define COLUMNS (\d+)', ui).group(1))
        script = (ROOT/'initramfs/production/recovery.sh').read_text()
        calls = re.findall(r"recovery_screen ((?:'[^']*'|\"[^\"]*\"|\"\$1\")(?: (?:'[^']*'|\"[^\"]*\"))*)", script)
        self.assertGreater(len(calls), 10)
        # Both initial startup and resume after charging use the live estimate.
        installs = [call for call in calls if call.startswith("'Installing update'")]
        self.assertEqual(installs, ["'Installing update' 'Keep the player turned on.'"] * 2)
        for call in calls:
            for line in re.findall(r"'([^']*)'|\"([^\"]*)\"", call):
                text = line[0] or line[1]
                self.assertLessEqual(len(text), columns, text)
        for reason in re.findall(r"recovery_stuck '([^']*)'", script):
            self.assertLessEqual(len(reason), columns, reason)

    def test_explicit_rescue_never_mounts_a_filesystem(self):
        result,events,_=self.exercise(cmdline='rdinit=/init y2.rescue=1')
        self.assertEqual(result.returncode,99,result.stderr)
        self.assertNotIn('mount -t ext4',events)

    def rescued(self,supplies,plugged='',unplugged='',reason='storage',code='b1',cmdline='',screen_fails=False):
        """The real rescue(), its console loop replaced by a wait; A charger comes and goes at these checks."""
        script=(ROOT/'initramfs/production/init').read_text()
        body=script[script.index('charger_online() {'):script.index('\n# OTA-35',script.index('rescue() {'))]
        loop=body.index('    while :; do\n        /bin/busybox sh')
        body=body[:loop]+'    wait\n}\n'
        with tempfile.TemporaryDirectory() as directory:
            p=Path(directory)
            for d in ('dev','sys/class/backlight/y2','bin','sbin','proc','run/y2'): (p/d).mkdir(parents=True)
            (p/'proc/cmdline').write_text(cmdline+'\n')
            for name,text in {
                'bin/busybox':'[ "$1" != killall ] || { echo "stop $2" >> ROOT/screen; exit 1; }\nexec "$@"',
                # Stays, as the real one: the rescue must go on beside it.
                'sbin/y2-recovery-ui':'n=0; until [ -e ROOT/ledger ] || [ $n = 50 ]; do sleep 0.1; n=$((n+1)); done; '
                    '[ $n = 50 ] && echo held >> ROOT/screen; echo screen >> ROOT/screen; exit '+str(int(screen_fails)),
                'sbin/reborn-splash':'echo "splash $*" >> ROOT/screen'}.items():
                (p/name).write_text('#!/bin/sh\n'+text.replace('ROOT',str(p))+'\n');(p/name).chmod(0o755)
            (p/'sys/class/backlight/y2/bl_power').write_text('0\n')
            for name,(kind,online) in supplies.items():
                (p/'sys/class/power_supply'/name).mkdir(parents=True)
                (p/'sys/class/power_supply'/name/'type').write_text(kind+'\n')
                (p/'sys/class/power_supply'/name/'online').write_text(online+'\n')
            stubs="""y2_stage() { :; }
n=0
sleep() { n=$((n+1)); [ "$n" != "$PLUGGED" ] || echo 1 > ROOT/sys/class/power_supply/usb/online
 [ "$n" != "$UNPLUGGED" ] || echo 0 > ROOT/sys/class/power_supply/usb/online
 [ "$n" -lt 400 ] || { echo "waited $n" >> ROOT/ledger; exit 0; }; }
sync() { echo sync >> ROOT/ledger; }
poweroff() { echo "poweroff $* after $n, light $(cat ROOT/sys/class/backlight/y2/bl_power)" >> ROOT/ledger; }
""".replace('ROOT',str(p))
            body=re.sub(r'(?<![A-Za-z0-9_./])/(?:sbin|bin|dev|sys|proc|run)(?=/)',lambda m:str(p)+m.group(),body)
            result=subprocess.run(['sh','-c',stubs+body+'rescue "$CODE" "$REASON"\n'],env=os.environ|{'CODE':code,'PLUGGED':plugged,'UNPLUGGED':unplugged,'REASON':reason},
                                  text=True,capture_output=True,timeout=60)
            self.assertEqual(result.returncode,0,result.stderr)
            read=lambda name:(p/name).read_text().splitlines() if (p/name).exists() else []
            self.screen=(read('screen'),read('run/y2/recovery-screen'))
            return read('ledger')

    def test_rescue_turns_off_after_ten_minutes_without_a_charger(self):
        off=['sync','poweroff -f after 300, light 4']
        self.assertEqual(self.rescued({'BAT0':('Battery','1'),'usb':('USB','0')}),off)
        self.assertEqual(self.rescued({}),off)

    def test_rescue_says_what_went_wrong(self):
        self.rescued({},code='s2',reason='filesystem check failed (4) on /dev/mmcblk0p7')
        self.assertEqual(self.screen,(['stop reborn-splash','screen'],
            ["Couldn't Start (S2)",'Storage could not be read.','(filesystem check failed','(4) on /dev/mmcblk0p7)',
             'Connect the player','to a computer.']))
        self.rescued({},screen_fails=True)
        self.assertEqual(self.screen[0][-2:],['screen','splash --failed'])
        self.rescued({},cmdline='rdinit=/init y2.rescue=1')
        self.assertEqual(self.screen,([],[]),'the console was asked for')

    def test_every_rescue_reason_fits_the_screen(self):
        ui=(ROOT/'tools/update/recovery-ui.c').read_text()
        columns,lines=(int(re.search(r'#define '+n+r' (\d+)',ui).group(1)) for n in ('COLUMNS','LINES'))
        script=(ROOT/'initramfs/production/init').read_text()
        functions=script[script.index('rescue_words() {'):script.index('\nrescue() {')]
        reasons=re.findall(r"\brescue (\w\d) '([^']*)'",script)+[('s2','filesystem check failed (127) on /dev/mmcblk0p7'),('s1','missing Y2DATA: named a name that is f')]
        self.assertGreater(len(reasons),25)
        with tempfile.TemporaryDirectory() as p:
            (Path(p)/'busybox').write_text('#!/bin/sh\n[ "$1" = killall ] || exec "$@"\n');(Path(p)/'busybox').chmod(0o755)
            functions=functions.replace('/bin/busybox',p+'/busybox').replace('/run/y2',p).replace('/sbin/y2-recovery-ui',':')
            for code,reason in reasons:
                subprocess.run(['sh','-c',functions+'\nrescue_screen "$1" "$2"','sh',code,reason],check=True,timeout=10)
                shown=(Path(p)/'recovery-screen').read_text().splitlines()
                with self.subTest(reason=reason):
                    self.assertLessEqual(len(shown),lines)
                    self.assertLessEqual(max(map(len,shown)),columns)
                    self.assertIn('('+code.upper()+')',shown[0])
                    self.assertIn('('+reason+')',' '.join(shown))
                    # A first install whose data part broke off never had an update.
                    words={'s':'Storage could not be read.','u':'The update did not finish.','b':'The system did not start.'}
                    self.assertEqual(shown[1],words[code[0]])

    def test_rescue_stays_on_with_a_charger(self):
        for kind in ('USB','Mains'):
            with self.subTest(kind=kind):
                self.assertEqual(self.rescued({'usb':(kind,'1')}),['waited 400'])
        self.assertEqual(self.rescued({'usb':('USB','0')},plugged='299',unplugged='310'),['waited 400'])

    def test_running_system_restarts_after_a_panic_but_the_rescue_never_does(self):
        # Owner decision 2026-10-28: panic=10 from the handover on (the command
        # line's panic=0 stays for the rescue); a failed handover puts it back.
        result,events,_=self.exercise()
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(self.panic,'10\n')
        for failure in ('move','exec','fsck'):
            with self.subTest(failure=failure):
                result,events,_=self.exercise(failure)
                self.assertEqual(result.returncode,99,result.stderr)
                self.assertEqual(self.panic,'0\n')

    def test_failed_mount_move_rolls_back_before_rescue(self):
        result,events,_=self.exercise('move')
        self.assertEqual(result.returncode,99,result.stderr)
        self.assertIn('mount --move /newroot/proc /proc',events)
        self.assertNotIn('switch_root ',events)

    def test_failed_exec_restores_mounts_and_enters_rescue(self):
        result,events,_=self.exercise('exec')
        self.assertEqual(result.returncode,99,result.stderr)
        for name in ('dev','tmp','run','sys','proc'):
            self.assertIn('mount --move /newroot/'+name+' /'+name,events)
        self.assertIn('RESCUE b1 switch_root exec failed',events)
        self.assertNotIn('BUILDROOT INIT',events)


class InitramfsCommands(unittest.TestCase):
    def test_every_command_in_the_initramfs_scripts_exists_there(self):
        # The initramfs links only a few BusyBox applets. `touch` (8.23 test build: recovery never
        # restarted after an install), `head` and `date` (8.22 test build: empty health files) were
        # missing and failed silently. Call others through /bin/busybox.
        import re
        builder = (ROOT/'tools/build/dev_initramfs.py').read_text()
        linked = set(re.findall(r"'([a-z_0-9]+)'", builder[builder.index('for applet in ('):
                                                            builder.index("put('bin/'+applet")]))
        placed = {p.rsplit('/', 1)[1] for p in re.findall(r"(?:binary|put)\('((?:s?bin)/[A-Za-z0-9_.-]+)'", builder)}
        builtins = {'echo', 'printf', 'read', 'cd', 'test', 'true', 'false', 'exit', 'return', 'set', 'trap',
                    'wait', 'exec', 'shift', 'eval', 'export', 'local', 'unset', 'command', 'break', 'continue',
                    'umask', 'in', 'case', 'for'}
        keywords = {'if', 'then', 'else', 'elif', 'do', 'while', 'until', '!', '{', '}', 'fi', 'done', 'esac', '[', ':', '.'}
        scripts = {name: (ROOT/'initramfs/production'/name).read_text() for name in ('init', 'recovery.sh', 'storage.sh')}
        functions = {f for text in scripts.values() for f in re.findall(r'^\s*([A-Za-z_][A-Za-z0-9_]*)\(\)\s*\{', text, re.M)}
        missing = []
        for name, text in scripts.items():
            for number, line in enumerate(text.splitlines(), 1):
                if line.lstrip().startswith('#'):
                    continue
                labels = {w for m in re.findall(r'^\s*([^()\s]+)\)', line) for w in m.split('|')}
                code = re.sub(r'"(?:[^"\\]|\\.)*"|\'[^\']*\'', 'X', line)
                code = re.sub(r'\$\(\([^)]*\)\)|\$\{[^}]*\}|\[ [^]]* \]', 'X', code.split(' #', 1)[0])
                for segment in re.split(r'\$\(|`|;;|;|&&|\|\||\||\(|\)|&', code):
                    words = segment.split()
                    while words and (words[0] in keywords or '=' in words[0] or words[0][0] in '<>'):
                        words.pop(0)
                    if (not words or not re.fullmatch(r'[a-z][a-z0-9_.-]*', words[0]) or words[0] in labels or
                            re.fullmatch(r'[0-9a-f]{32,}', words[0])):
                        continue
                    word = words[0]
                    if word in builtins or word in functions or word in linked or word in placed:
                        continue
                    missing.append('%s:%d: %s' % (name, number, word))
        self.assertEqual(missing, [])
