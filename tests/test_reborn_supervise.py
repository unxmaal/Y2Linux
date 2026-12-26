"""reborn-supervise: the bounded restart budget, then the "Couldn't Start" screen
instead of a stale lit framebuffer (#49), a new budget on an SD card change and a
power-off on battery, and an error report saved where USB reaches it. The script
runs for real against a fake file tree."""
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SUPERVISE = ROOT / 'buildroot/package/reborn/reborn-supervise'
SH = shutil.which('busybox') and ['busybox', 'sh'] or ['sh']


class Supervise(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='rs-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for directory in ('data/reborn/logs', 'data/updates', 'run/reborn', 'run/y2', 'usr/bin', 'usr/sbin',
                          'usr/libexec', 'sys/block', 'sys/class/backlight/y2-backlight',
                          'sys/class/power_supply/BAT0', 'stand'):
            (self.root / directory).mkdir(parents=True)
        self.put('sys/class/power_supply/BAT0/status', 'Discharging\n')
        self.put('sys/class/backlight/y2-backlight/bl_power', '0\n')
        self.reborn_exit(101)
        self.tool('usr/libexec/reborn-splash', 'echo "start $*" >> %s\n'
                  'trap \'echo stop >> %s; exit 0\' TERM\nwhile :; do sleep 0.02; done\n'
                  % (self.root / 'splash.log', self.root / 'splash.log'))
        # `report save` saves only onto the storage named in saves-on, like a mounted one.
        self.put('saves-on', 'internal\n')
        self.tool('usr/sbin/y2-platform', 'echo "$*" >> %s\n'
                  '[ "$1" = report ] || exit 0\n'
                  '[ "$4" = "$(cat %s)" ] && echo \'{"saved": true}\' || echo \'{"reason": "not_mounted", "saved": false}\'\n'
                  % (self.root / 'platform.log', self.root / 'saves-on'))
        self.tool('stand/killall', 'echo "$*" >> %s\n' % (self.root / 'killall.log'))
        text = SUPERVISE.read_text()
        for path in ('/data', '/run', '/usr/bin/reborn', '/usr/libexec/reborn-splash', '/usr/sbin/y2-platform',
                     '/usr/libexec/y2-recovery-ui', '/sys/block', '/sys/class'):
            text = text.replace(path, str(self.root) + path)
        text = text.replace('sleep $((attempt * 2))', 'sleep 0').replace('nap 5', 'nap 0.05')
        # BusyBox sh runs its own killall whatever PATH says, so the name is rewritten too.
        text = text.replace('killall', str(self.root / 'stand/killall'))
        self.script = self.root / 'supervise'
        self.script.write_text(text.replace('-eq 600', '-eq 40'))
        self.process = None

    def tearDown(self):
        if self.process:
            # The whole session: a killed shell would leave the splash running.
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            self.process.wait(timeout=5)

    def put(self, name, text):
        (self.root / name).write_text(text)

    def tool(self, name, body):
        path = self.root / name
        path.write_text('#!/bin/sh\n' + body)
        path.chmod(0o755)

    def reborn_exit(self, status):
        self.tool('usr/bin/reborn', 'echo run >> %s\nexit %d\n' % (self.root / 'reborn.log', status))

    def lines(self, name):
        path = self.root / name
        return path.read_text().splitlines() if path.exists() else []

    def shutdowns(self):
        return [line for line in self.lines('platform.log') if line.startswith('shutdown')]

    def reports(self):
        return [line for line in self.lines('platform.log') if line.startswith('report')]

    def start(self):
        path = '%s:%s' % (self.root / 'stand', os.environ['PATH'])
        self.process = subprocess.Popen(SH + [str(self.script)], start_new_session=True,
                                        env=dict(os.environ, PATH=path))

    def wait(self, predicate, seconds=10):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if predicate():
                return
            time.sleep(.02)
        self.fail('deadline expired')

    def test_clean_exit_ends_supervision_without_a_failure_screen(self):
        self.reborn_exit(0)
        self.start()
        self.assertEqual(self.process.wait(timeout=10), 0)
        self.assertEqual(self.lines('reborn.log'), ['run'])
        self.assertEqual(self.lines('splash.log'), [])
        self.assertEqual(self.lines('platform.log'), [])

    def test_exhausted_budget_shows_the_screen_and_a_card_change_retries(self):
        self.put('data/updates/state.json', '{"state": "PendingHealth"}')
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed'])
        self.assertEqual(len(self.lines('reborn.log')), 5)
        self.assertEqual(self.lines('sys/class/backlight/y2-backlight/bl_power'), ['4'])
        self.assertIn('restart_budget_exhausted', self.lines('data/reborn/logs/supervisor-last.json')[0])
        (self.root / 'sys/block/mmcblk1').mkdir()               # the user inserts or removes the card
        self.wait(lambda: len(self.lines('splash.log')) == 3)
        self.assertEqual(self.lines('splash.log'), ['start --failed', 'stop', 'start --failed'])
        self.assertEqual(len(self.lines('reborn.log')), 10)
        # An update waiting for its health check is never powered off; the light goes out.
        self.wait(lambda: self.lines('splash.log')[-1:] == ['stop'])
        time.sleep(.3)
        self.assertEqual(self.shutdowns(), [])
        self.assertEqual(self.lines('sys/class/backlight/y2-backlight/bl_power'), ['4'])
        self.assertIsNone(self.process.poll())

    def test_on_battery_the_player_powers_off_after_the_wait(self):
        self.start()
        self.wait(lambda: self.shutdowns() == ['shutdown poweroff --reason service'])
        self.assertEqual(self.lines('splash.log'), ['start --failed', 'stop'])
        self.assertIn('poweroff', self.lines('data/reborn/logs/supervisor-last.json')[0])

    def test_on_the_charger_only_the_light_goes_out(self):
        self.put('sys/class/power_supply/BAT0/status', 'Charging\n')
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed', 'stop'])
        time.sleep(.3)
        self.assertEqual(self.shutdowns(), [])

    def test_the_screen_saves_one_report_a_boot_onto_internal_storage(self):
        self.put('data/updates/state.json', '{"state": "PendingHealth"}')
        self.start()
        self.wait(lambda: self.reports() == ['report save --to internal --topic crash'])
        (self.root / 'sys/block/mmcblk1').mkdir()               # a new budget, the same boot
        self.wait(lambda: len(self.lines('splash.log')) == 3)
        time.sleep(.3)
        self.assertEqual(self.reports(), ['report save --to internal --topic crash'])

    def test_without_internal_storage_the_report_goes_onto_the_sd_card(self):
        self.put('saves-on', 'sd\n')
        self.start()
        self.wait(lambda: self.reports() == ['report save --to internal --topic crash',
                                             'report save --to sd --topic crash'])

    def test_a_stop_ends_the_screen_at_once(self):
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed'])
        self.process.send_signal(signal.SIGTERM)         # S90reborn stop signals the supervisor only
        self.assertEqual(self.process.wait(timeout=3), 0)
        self.wait(lambda: self.lines('splash.log') == ['start --failed', 'stop'], seconds=3)

    def begin(self):
        self.start()
        # Each started script, also one that a failed subtest left behind.
        self.addCleanup(self.end, self.process)

    def end(self, process):
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=5)

    def stay(self):
        # The screen is not given up while a test reads it.
        self.script.write_text(self.script.read_text().replace('-eq 40', '-eq 100000'))

    def text_screen(self, then='while :; do sleep 0.02; done'):
        # Lights the panel and leaves it lit when stopped, as y2-recovery-ui does.
        log = self.root / 'ui.log'
        self.tool('usr/libexec/y2-recovery-ui',
                  'trap \'echo stop >> %s; exit 0\' TERM\necho 0 > %s\n'
                  'echo "start $(head -n 1 %s 2>/dev/null)" >> %s\n%s\n'
                  % (log, self.root / 'sys/class/backlight/y2-backlight/bl_power',
                     self.root / 'killall.log', log, then))

    def reborn_says(self, *records, end='exit 101'):
        self.put('says', ''.join(record + '\n' for record in records))
        self.tool('usr/bin/reborn', 'echo run >> %s\ncat %s >&2\n%s\n'
                  % (self.root / 'reborn.log', self.root / 'says', end))

    def fatal(self, message, reason='screen'):
        record = {'event': 'fatal', 'level': 'ERROR', 'message': message}
        if reason:
            record['reason'] = reason
        record['subsystem'] = 'startup'
        return json.dumps(record, separators=(',', ':'))

    def screen(self):
        path = self.root / 'run/y2/recovery-screen'
        end = time.monotonic() + 10
        while not path.exists():
            if time.monotonic() > end:
                self.fail('/run/y2/recovery-screen is not written')
            time.sleep(.02)
        return path.read_text().splitlines()

    def saved_screen(self):
        self.screen()
        self.wait(lambda: self.screen()[-2] != 'Saving a report...')
        return self.screen()

    def stop(self):
        self.process.send_signal(signal.SIGTERM)
        self.assertEqual(self.process.wait(timeout=3), 0)

    def shown(self, **says):
        self.reborn_says(*says.pop('records'), **says)
        self.begin()
        lines = self.saved_screen()
        self.stop()
        return lines

    def test_the_screen_names_the_reason(self):
        self.text_screen()
        self.stay()
        for reason, words in (('screen', 'No picture after 5 tries.'),
                              ('audio', 'The app stopped 5 times.'),
                              (None, 'The app stopped 5 times.')):
            with self.subTest(reason=reason):
                records = ['{"event":"boot"}', self.fatal('no panel', reason)]
                self.assertEqual(self.shown(records=records),
                                 ["Couldn't Start", words, '(no panel)',
                                  'Report: Internal Storage', 'Connect to a computer.'])

    def test_an_unknown_end_names_the_signal_or_status(self):
        self.text_screen()
        self.stay()
        # A real SEGV would call the host's crash reporter; the shell reports one as 139.
        for end, error in (('exit 101', '(exit 101)'), ('exit 139', '(signal 11)'),
                           ('kill -KILL $$', '(signal 9)')):
            with self.subTest(end=end):
                # Only the last line counts.
                records = [self.fatal('old'), 'thread main panicked']
                self.assertEqual(self.shown(records=records, end=end)[1:3],
                                 ['The app stopped 5 times.', error])

    def test_a_quote_in_the_error_is_shown(self):
        self.text_screen()
        self.stay()
        message = 'x "q" \\ y \\"z"\\\\ \\n'
        self.assertEqual(self.shown(records=[self.fatal(message)])[2], '(%s)' % message)

    def test_the_screen_says_where_the_report_is(self):
        self.text_screen()
        self.stay()
        for saves, line in (('internal', 'Report: Internal Storage'), ('sd', 'Report: SD card'),
                            ('nowhere', 'No report could be saved.')):
            with self.subTest(saves=saves):
                (self.root / 'run/reborn/report-saved').unlink(missing_ok=True)
                self.put('saves-on', saves + '\n')
                self.assertEqual(self.shown(records=[])[-2], line)
        # While it is saved, then again later in the same boot.
        (self.root / 'run/reborn/report-saved').unlink()
        self.tool('usr/sbin/y2-platform', 'echo "$*" >> %s\n'
                  'while [ ! -e %s ]; do sleep 0.02; done\necho \'{"saved": true}\'\n'
                  % (self.root / 'platform.log', self.root / 'go'))
        self.begin()
        self.assertEqual(self.screen()[-2], 'Saving a report...')
        (self.root / 'sys/block/mmcblk1').mkdir()       # a new budget while still saving
        self.wait(lambda: len(self.lines('reborn.log')) >= 10)
        self.wait(lambda: self.lines('ui.log')[-1] == 'start reborn-splash')
        self.wait(lambda: len([l for l in self.lines('ui.log') if l != 'stop']) >= 5)
        self.assertEqual(self.screen()[-2], 'Saving a report...')
        self.put('go', '')
        self.assertEqual(self.saved_screen()[-2], 'Report: Internal Storage')
        self.stop()
        self.begin()
        self.assertEqual(self.screen()[-2], 'Report: Internal Storage')

    def test_a_long_error_has_two_lines(self):
        self.text_screen()
        self.stay()
        self.put('saves-on', 'nowhere\n')
        long = 'DRM/GBM/EGL initialization failed: -19, errno=2 (No such file or directory), x'
        for error, shown in (
                (long, ['(DRM/GBM/EGL initialization', 'failed: -19, errno=2 (No)']),
                ('a' * 26, ['(' + 'a' * 26 + ')']),
                ('a' * 20 + ' ' + 'b' * 27, ['(' + 'a' * 20, 'b' * 27 + ')']),
                ('a' * 20 + ' ' + 'b' * 28, ['(' + 'a' * 20, 'b' * 27 + ')']),
                ('/' * 90, ['(' + '/' * 27, '/' * 27 + ')'])):
            with self.subTest(error):
                lines = self.shown(records=[self.fatal(error)])
                self.assertEqual(lines[2:-2], shown)
                self.assertEqual(lines[-2:], ['No report could be saved.', 'Connect to a computer.'])
                self.assertEqual([line for line in lines if len(line) > 28], [])

    def test_without_the_text_screen_the_old_one_shows(self):
        self.stay()
        for name, then in (('missing', None), ('ends', 'sleep 0.3; exit 1')):
            with self.subTest(name):
                (self.root / 'splash.log').unlink(missing_ok=True)
                if then:
                    self.text_screen(then)
                self.begin()
                self.screen()
                self.wait(lambda: self.lines('splash.log') == ['start --failed'])
                time.sleep(.3)
                self.assertEqual(self.lines('splash.log'), ['start --failed'])
                self.stop()
        self.assertEqual(len(self.lines('ui.log')), 1)

    def test_the_boot_screen_goes_first(self):
        self.stay()
        self.tool('usr/libexec/reborn-splash', 'echo "start $(head -n 1 %s)" >> %s\n'
                  'while :; do sleep 0.02; done\n'
                  % (self.root / 'killall.log', self.root / 'splash.log'))
        self.begin()
        self.screen()
        self.wait(lambda: self.lines('splash.log') == ['start reborn-splash'])
        self.stop()
        (self.root / 'killall.log').unlink()
        self.text_screen()
        self.begin()
        self.screen()
        self.wait(lambda: self.lines('ui.log') == ['start reborn-splash'])

    def test_a_card_change_while_the_screen_starts_counts(self):
        self.stay()
        self.text_screen()
        self.tool('stand/killall', 'mkdir %s\n' % (self.root / 'sys/block/mmcblk1'))
        self.begin()
        self.wait(lambda: len(self.lines('reborn.log')) == 10)

    def test_a_stop_before_the_screen_starts_leaves_no_text(self):
        self.text_screen()
        self.stay()
        self.put('run/reborn/report-saved', 'internal\n')
        path = self.root / 'run/y2/recovery-screen'
        self.begin()
        end = time.monotonic() + 10
        while not path.exists() and time.monotonic() < end:
            pass
        self.stop()
        self.assertFalse(path.exists())

    def test_the_light_goes_out_with_the_text_screen(self):
        light = 'sys/class/backlight/y2-backlight/bl_power'
        self.text_screen()
        self.stay()
        for end in ('card', 'stop'):
            with self.subTest(end):
                (self.root / 'ui.log').unlink(missing_ok=True)
                self.reborn_exit(101)
                self.begin()
                self.screen()
                self.wait(lambda: len(self.lines('ui.log')) == 1)
                self.assertEqual(self.lines(light), ['0'])
                if end == 'card':
                    self.reborn_exit(0)      # nothing after the screen touches the light
                    (self.root / 'sys/block/mmcblk1').mkdir()
                    self.assertEqual(self.process.wait(timeout=10), 0)
                else:
                    self.stop()
                self.assertEqual(self.lines(light), ['4'])
                self.assertFalse((self.root / 'run/y2/recovery-screen').exists())


if __name__ == '__main__':
    unittest.main()
