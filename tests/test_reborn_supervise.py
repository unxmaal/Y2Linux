"""reborn-supervise: the bounded restart budget, then the "Couldn't Start" screen
instead of a stale lit framebuffer (#49), a new budget on an SD card change and a
power-off on battery, and an error report saved where USB reaches it. The script
runs for real against a fake file tree."""
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
SUPERVISE = ROOT / 'buildroot/package/reborn/reborn-supervise'
S90 = ROOT / 'buildroot/package/reborn/S90reborn'
SH = shutil.which('busybox') and ['busybox', 'sh'] or ['sh']
# Made up. The project's own key is in no test.
KEY = 'not-a-real-key-5f1c'
NAMESPACE = unittest.skipUnless(shutil.which('unshare') and
                                subprocess.run(['unshare', '-rm', 'true'], capture_output=True).returncode == 0,
                                'no user namespace to mount in (unshare -rm)')


class Supervise(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='rs-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for directory in ('data/reborn/logs', 'data/logs', 'data/updates', 'data/bluetooth', 'usr/share/reborn', 'run/reborn', 'run/y2', 'usr/bin', 'usr/sbin',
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
        self.tool('usr/sbin/y2-platform', self.player_start() + 'echo "$*" >> %s\n'
                  '[ "$1" = report ] || exit 0\n'
                  '[ "$4" = "$(cat %s)" ] && echo \'{"saved": true}\' || echo \'{"reason": "not_mounted", "saved": false}\'\n'
                  % (self.root / 'platform.log', self.root / 'saves-on'))
        self.tool('stand/killall', 'echo "$*" >> %s\n' % (self.root / 'killall.log'))
        # No test can give a file to group 991: this one writes down the group, the file and its mode by then.
        self.tool('stand/chgrp', 'echo "$1 ${2##*/} $(stat -c %%a "$2")" >> %s\n' % (self.root / 'chgrp.log'))
        text = SUPERVISE.read_text()
        for path in ('/data', '/run', '/usr/bin/reborn', '/usr/libexec/reborn-splash', '/usr/sbin/y2-platform',
                     '/usr/libexec/y2-recovery-ui', '/usr/share/reborn', '/sys/block', '/sys/class'):
            text = text.replace(path, str(self.root) + path)
        text = text.replace('$((attempt * 2))', '0').replace('nap 5', 'nap 0.05')
        # BusyBox sh runs its own killall whatever PATH says, so the names are rewritten too.
        for name in ('killall', 'chgrp'):
            text = text.replace(name, str(self.root / 'stand' / name))
        self.script = self.root / 'supervise'
        self.script.write_text(text.replace(' 600 ]', ' 40 ]'))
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

    def player_start(self):
        """y2-platform's `player-start`: notes its pid and turns into the player."""
        return '[ "$1" != player-start ] || { echo "$$ $*" >> %s; exec %s; }\n' % (
            self.root / 'started.log', self.root / 'usr/bin/reborn')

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

    def test_the_player_is_started_through_the_command(self):
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed'])
        self.assertEqual([line.split(' ', 1)[1] for line in self.lines('started.log')], ['player-start'] * 5)
        self.assertEqual(self.lines('reborn.log'), ['run'] * 5)

    def test_process_pid_is_the_players(self):
        self.tool('usr/bin/reborn', 'echo $$ >> %s\nexec sleep 60\n' % (self.root / 'reborn.log'))
        self.start()
        self.wait(lambda: self.lines('reborn.log') and self.lines('run/y2/player/process.pid'))
        pid = self.lines('reborn.log')
        self.assertEqual(self.lines('run/y2/player/process.pid'), pid)
        self.assertEqual(self.lines('started.log'), [pid[0] + ' player-start'])
        # A stop reaches the player itself.
        self.process.send_signal(signal.SIGTERM)
        self.assertEqual(self.process.wait(timeout=5), 0)
        self.wait(lambda: not Path('/proc', pid[0]).exists(), 1)

    def wrong_rights(self):
        """`player-start` could not make the player's user, as service/player.rs tells it."""
        record = {'details': {'error': 'errno 1', 'step': 'groups'}, 'event': 'fatal', 'level': 'ERROR',
                  'message': 'The app has the wrong rights.', 'reason': 'other', 'subsystem': 'startup'}
        record = json.dumps(record, separators=(',', ':'))
        self.tool('usr/sbin/y2-platform', 'echo "$*" >> %s\ncase "$1" in\n'
                  'player-start) echo \'%s\' >&2; exit 125 ;;\nreport) echo \'{"saved": true}\' ;;\nesac\n'
                  % (self.root / 'platform.log', record))
        return record

    def test_wrong_rights_are_not_tried_again(self):
        self.text_screen()
        self.stay()
        record = self.wrong_rights()
        self.begin()
        self.assertEqual(self.saved_screen(), ["Couldn't Start (R1)", 'The app could not start.', '(The app has the wrong',
                                               'rights.)', 'Report: Internal Storage', 'Connect to a computer.'])
        self.assertEqual(self.lines('platform.log'), ['player-start', 'report save --to internal --topic crash'])
        self.assertEqual(self.lines('data/logs/player/startup-last.jsonl'), [record])
        self.assertEqual(self.lines('data/logs/player/supervisor-last.json'),
                         ['{"event":"restart_budget_exhausted","attempts":1}'])
        self.assertEqual(self.lines('reborn.log'), [])
        # A card change starts it anew, once.
        self.screens(1)
        (self.root / 'sys/block/mmcblk1').mkdir()
        self.wait(lambda: len(self.lines('ui.log')) == 3)
        self.assertEqual(self.lines('platform.log').count('player-start'), 2)

    def test_any_other_failure_is_tried_five_times(self):
        for status in (1, 124, 126, 127):
            with self.subTest(status):
                for name in ('reborn.log', 'splash.log'):
                    (self.root / name).unlink(missing_ok=True)
                self.reborn_exit(status)
                self.start()
                self.wait(lambda: self.lines('splash.log') == ['start --failed'])
                self.assertEqual(len(self.lines('reborn.log')), 5)
                self.assertEqual(self.lines('data/logs/player/supervisor-last.json'),
                                 ['{"event":"restart_budget_exhausted","attempts":5}'])
                self.process.send_signal(signal.SIGTERM)
                self.assertEqual(self.process.wait(timeout=5), 0)

    def test_exhausted_budget_shows_the_screen_and_a_card_change_retries(self):
        self.put('data/updates/state.json', '{"state": "PendingHealth"}')
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed'])
        self.assertEqual(len(self.lines('reborn.log')), 5)
        self.assertEqual(self.lines('sys/class/backlight/y2-backlight/bl_power'), ['4'])
        self.assertIn('restart_budget_exhausted', self.lines('data/logs/player/supervisor-last.json')[0])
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
        self.assertIn('poweroff', self.lines('data/logs/player/supervisor-last.json')[0])

    def test_on_the_charger_only_the_light_goes_out(self):
        self.put('sys/class/power_supply/BAT0/status', 'Charging\n')
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed', 'stop'])
        time.sleep(.3)
        self.assertEqual(self.shutdowns(), [])

    def test_unplugged_after_the_light_went_out_it_powers_off(self):
        self.put('sys/class/power_supply/BAT0/status', 'Charging\n')
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed', 'stop'])
        time.sleep(.3)
        self.put('sys/class/power_supply/BAT0/status', 'Discharging\n')
        time.sleep(.15)
        self.assertEqual(self.shutdowns(), [])     # ten minutes on battery first
        self.wait(lambda: self.shutdowns() == ['shutdown poweroff --reason service'])

    def test_a_power_off_that_failed_is_tried_again(self):
        self.start()
        self.wait(lambda: len(self.shutdowns()) == 2)
        self.assertEqual(self.lines('splash.log'), ['start --failed', 'stop'])

    def test_the_screen_saves_one_report_a_boot_onto_internal_storage(self):
        self.put('data/updates/state.json', '{"state": "PendingHealth"}')
        self.start()
        self.wait(lambda: self.reports() == ['report save --to internal --topic crash'])
        self.screens(1, 'splash.log')
        (self.root / 'sys/block/mmcblk1').mkdir()               # a new budget, the same boot
        self.wait(lambda: len(self.lines('splash.log')) == 3)
        time.sleep(.3)
        self.assertEqual(self.reports(), ['report save --to internal --topic crash'])

    def test_without_internal_storage_the_report_goes_onto_the_sd_card(self):
        self.put('saves-on', 'sd\n')
        self.start()
        self.wait(lambda: self.reports() == ['report save --to internal --topic crash',
                                             'report save --to sd --topic crash'])

    def test_a_card_put_in_later_gets_the_report_that_nothing_could_take(self):
        nowhere = ['report save --to internal --topic crash', 'report save --to sd --topic crash']
        self.put('saves-on', 'nowhere\n')
        self.stay()
        self.start()
        # The try is over, not only noted: the stand-in reads saves-on after it has noted the call.
        self.wait(lambda: 'No report could be saved.' in self.lines('run/y2/recovery-screen'))
        self.assertEqual(self.reports(), nowhere)
        self.put('saves-on', 'sd\n')
        self.screens(1, 'splash.log')
        (self.root / 'sys/block/mmcblk1').mkdir()
        self.wait(lambda: self.reports() == nowhere * 2)
        self.wait(lambda: self.lines('run/y2/player/report-saved') == ['sd'])
        self.screens(2, 'splash.log')
        (self.root / 'sys/block/mmcblk1').rmdir()               # it is saved now
        self.wait(lambda: len(self.lines('splash.log')) == 5)
        time.sleep(.3)
        self.assertEqual(self.reports(), nowhere * 2)

    def test_a_stop_ends_the_screen_at_once(self):
        self.start()
        self.wait(lambda: self.lines('splash.log') == ['start --failed'])
        self.process.send_signal(signal.SIGTERM)         # S90reborn stop signals the supervisor only
        self.assertEqual(self.process.wait(timeout=3), 0)
        self.wait(lambda: self.lines('splash.log') == ['start --failed', 'stop'], seconds=3)

    def test_a_stop_ends_the_pause_before_the_next_start(self):
        # The player's BusyBox runs the `sleep` program; another one may have its own, which a stop ends.
        text = self.script.read_text().replace('sleep ', shutil.which('sleep') + ' ')
        self.script.write_text(re.sub(r'(sleep|nap) 0\n', r'\1 8\n', text))
        self.start()
        self.wait(lambda: self.lines('data/logs/player/supervisor-last.json'))
        time.sleep(.2)
        self.process.send_signal(signal.SIGTERM)
        self.assertEqual(self.process.wait(timeout=3), 0)
        self.assertEqual(self.lines('reborn.log'), ['run'])

    def test_a_stop_while_a_program_is_started_leaves_none_behind(self):
        """The stop comes after the start, before the script has noted the pid."""
        text = self.script.read_text()
        notes = list(re.finditer(r'^ *(child|screen)=\$!$', text, re.M))
        lives = 'while :; do sleep 0.02; done\n'
        self.assertEqual(len(notes), 4)
        for name, note in zip(('repair', 'player', 'old screen', 'text screen'), notes):
            with self.subTest(name):
                self.script.write_text(text[:note.start()] + 'kill -TERM $$\n' + text[note.start():])
                (self.root / 'usr/libexec/y2-recovery-ui').unlink(missing_ok=True)
                if name == 'repair':
                    self.refuse(lives)
                    (self.root / 'stand/killall').write_text('#!/bin/sh\nmkdir %s\n' % (self.root / 'sys/block/mmcblk1'))
                elif name == 'player':
                    (self.root / 'run/y2/player/start-refused').unlink()
                    self.tool('usr/bin/reborn', lives)
                else:
                    self.reborn_exit(101)
                    if name == 'text screen':
                        self.text_screen()
                self.begin()
                self.assertEqual(self.process.wait(timeout=5), 0)
                self.wait(self.none_left, 3)

    def none_left(self):
        try:
            os.killpg(self.process.pid, 0)
        except ProcessLookupError:
            return True
        return False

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
        self.script.write_text(self.script.read_text().replace(' 40 ]', ' 100000 ]'))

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

    def screens(self, number, log='ui.log'):
        """That many screens have started. The text is there before the program is: one that is ended
        until then writes no line."""
        self.wait(lambda: sum(line.startswith('start') for line in self.lines(log)) >= number)

    def shown(self, **says):
        self.reborn_says(*says.pop('records'), **says)
        before = sum(line.startswith('start') for line in self.lines('ui.log'))
        self.begin()
        lines = self.saved_screen()
        self.screens(before + 1)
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
                                 ["Couldn't Start (R1)", words, '(no panel)',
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
                (self.root / 'run/y2/player/report-saved').unlink(missing_ok=True)
                self.put('saves-on', saves + '\n')
                self.assertEqual(self.shown(records=[])[-2], line)
        # While it is saved, then again later in the same boot.
        (self.root / 'run/y2/player/report-saved').unlink(missing_ok=True)
        self.tool('usr/sbin/y2-platform', self.player_start() + 'echo "$*" >> %s\n'
                  'while [ ! -e %s ]; do sleep 0.02; done\necho \'{"saved": true}\'\n'
                  % (self.root / 'platform.log', self.root / 'go'))
        self.begin()
        self.assertEqual(self.screen()[-2], 'Saving a report...')
        self.screens(4)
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

    def test_a_screen_that_misses_the_stop_does_not_hold_the_player_up(self):
        """A TERM between fork and exec is lost in the shell's own handler: the first one is lost here."""
        for name, trap in (('the first', 'trap "exit 0" TERM'), ('each', ':')):
            with self.subTest(name):
                self.stay()
                (self.root / 'reborn.log').unlink(missing_ok=True)
                self.tool('usr/libexec/y2-recovery-ui',
                          "trap '%s' TERM\n: > %s\nwhile :; do sleep 0.02; done\n" % (trap, self.root / 'ui-up'))
                self.begin()
                self.wait((self.root / 'ui-up').exists)
                card = self.root / 'sys/block/mmcblk1'
                card.mkdir()
                self.wait(lambda: len(self.lines('reborn.log')) == 10)
                self.stop()
                card.rmdir()
                (self.root / 'ui-up').unlink()

    def test_a_screen_that_cannot_end_does_not_hold_the_player_up(self):
        """Stuck in the kernel, a program outlives KILL: here no signal reaches it."""
        self.tool('stand/logger', 'echo "$*" >> %s\n' % (self.root / 'syslog'))
        self.script.write_text(self.script.read_text().replace('set -u\n', """set -u
kill() { [ -n "$screen" ] && [ "${2:-}" = "$screen" ] || command kill "$@"; }
""", 1).replace('logger -t', '%s -t' % (self.root / 'stand/logger')))
        self.text_screen()
        for end in ('card', 'stop'):
            with self.subTest(end):
                (self.root / 'reborn.log').unlink(missing_ok=True)
                (self.root / 'syslog').unlink(missing_ok=True)
                self.stay()
                self.begin()
                self.screen()
                if end == 'card':
                    card = self.root / 'sys/block/mmcblk1'
                    card.mkdir()
                    self.wait(lambda: len(self.lines('reborn.log')) == 10, 8)
                    card.rmdir()
                self.process.send_signal(signal.SIGTERM)
                self.assertEqual(self.process.wait(timeout=8), 0)
                self.assertIn('does not end', self.lines('syslog')[0])
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process = None

    def test_a_stop_before_the_screen_starts_leaves_no_text(self):
        self.text_screen()
        self.stay()
        (self.root / 'run/y2/player').mkdir()
        self.put('run/y2/player/report-saved', 'internal\n')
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

    # ---- where root writes ----------------------------------------------------------------------------

    # The player's error output when /data takes none.
    MEMORY = 'run/y2/player/startup-last.jsonl'

    def told(self, end='exit 101'):
        """Reborn says one fatal line and notes the pid it is, the log it got and what is in it before."""
        self.put('says', self.fatal('no panel') + '\n')
        self.tool('usr/bin/reborn', 'echo "$$ $(readlink /proc/$$/fd/2)" >> %s\ncat %s >&2\n%s\n'
                  % (self.root / 'reborn.log', self.root / 'says', end))

    def logs(self):
        """The error output of each start, below the root."""
        return [line.split(' ', 1)[1].replace(str(self.root.resolve()) + '/', '') for line in self.lines('reborn.log')]

    def exhausted(self):
        self.text_screen()
        self.stay()
        self.begin()
        return self.saved_screen()

    def outside(self):
        """Every path under the player's own folders."""
        return [str(p) for name in ('data/reborn', 'run/reborn') for p in (self.root / name).rglob('*')]

    def test_root_writes_only_into_its_own_folders(self):
        before = self.outside()
        self.told()
        self.assertEqual(self.exhausted()[2], '(no panel)')
        run, logs = self.root / 'run/y2/player', self.root / 'data/logs/player'
        self.assertEqual(self.logs(), ['data/logs/player/startup-last.jsonl'] * 5)
        self.assertEqual((logs / 'startup-last.jsonl').read_text(), self.fatal('no panel') + '\n')
        self.assertIn('restart_budget_exhausted', (logs / 'supervisor-last.json').read_text())
        self.assertEqual((run / 'process.pid').read_text().strip(), self.lines('reborn.log')[-1].split()[0])
        self.assertEqual((run / 'report-saved').read_text(), 'internal\n')
        for path, mode in ((run, 0o700), (logs, 0o700), (logs / 'startup-last.jsonl', 0o600),
                           (run / 'process.pid', 0o600)):
            self.assertEqual(path.stat().st_mode & 0o7777, mode, path)
        self.assertEqual(self.outside(), before)
        self.put('run/y2/player/supervisor.pid', '1\n')
        self.stop()
        self.assertEqual([p.name for p in run.iterdir()], ['report-saved'])

    def test_the_folders_are_made_again_before_every_attempt(self):
        self.told()
        # Each attempt takes both folders away, as an update or a reset may.
        self.tool('usr/bin/reborn', self.root.joinpath('usr/bin/reborn').read_text().split('\n', 1)[1]
                  .replace('exit 101', 'sleep 0.1\nrm -r %s %s\nexit 101'
                           % (self.root / 'data/logs', self.root / 'run/y2/player')))
        self.exhausted()
        self.assertEqual(self.logs(), ['data/logs/player/startup-last.jsonl'] * 5)
        self.assertIn('restart_budget_exhausted', self.lines('data/logs/player/supervisor-last.json')[0])
        self.assertEqual(self.lines('run/y2/player/report-saved'), ['internal'])

    def test_the_player_starts_when_its_log_cannot_be_opened(self):
        logs = self.root / 'data/logs'
        player = logs / 'player'

        def blocked():
            (player / 'startup-last.jsonl' / 'x').mkdir(parents=True)
            (player / 'supervisor-last.json' / 'x').mkdir(parents=True)
        for name, make in (('no logs folder can be made', lambda: logs.write_text('keep')),
                           ('no player folder can be made', lambda: (logs.mkdir(), player.write_text('keep'))),
                           ('the logs are folders', blocked)):
            with self.subTest(name):
                shutil.rmtree(logs) if logs.is_dir() else logs.unlink()
                (self.root / 'reborn.log').unlink(missing_ok=True)
                make()
                self.told()
                shown = self.exhausted()
                self.stop()
                self.assertEqual(self.logs(), [self.MEMORY] * 5)
                self.assertEqual(shown[2], '(no panel)')
                for path in (logs, player):
                    if path.is_file():
                        self.assertEqual(path.read_text(), 'keep')

    def test_the_screen_and_report_come_without_the_run_folder(self):
        self.put('run/y2/player', 'keep')
        self.told()
        self.assertEqual(self.exhausted()[2], '(no panel)')
        self.assertEqual(self.logs(), ['data/logs/player/startup-last.jsonl'] * 5)
        self.assertEqual(self.reports()[0], 'report save --to internal --topic crash')
        self.assertEqual((self.root / 'run/y2/player').read_text(), 'keep')

    @NAMESPACE
    def test_the_player_starts_on_a_full_or_read_only_or_late_data(self):
        self.text_screen()
        self.stay()
        data = self.root / 'data'
        self.put('old', self.fatal('old') + '\n')
        fill = 'mkdir -p %s/logs/player; cp %s/old %s/logs/player/startup-last.jsonl; ' % (data, self.root, data)
        written = 'data/logs/player/startup-last.jsonl'
        for name, mount, logs in (
                ('full, no folder', 'mount -t tmpfs -o nr_inodes=2 t %s; mkdir %s/logs' % (data, data), self.MEMORY),
                ('full, with the folder', 'mount -t tmpfs -o size=8k t %s; %s'
                 'cat /dev/zero > %s/fill 2>/dev/null || :' % (data, fill, data), written),
                ('read-only, no folder',
                 'mount -t tmpfs t %s; mkdir %s/logs; mount -o remount,bind,ro %s' % ((data,) * 3), self.MEMORY),
                ('read-only, with the folder',
                 'mount -t tmpfs t %s; %smount -o remount,bind,ro %s' % (data, fill, data), self.MEMORY),
                ('late', '', None)):
            with self.subTest(name):
                (self.root / 'reborn.log').unlink(missing_ok=True)
                self.told(end='[ -e %s/late ] || { mount -t tmpfs t %s; : > %s/late; }\nexit 101' % ((data,) * 3)
                          if name == 'late' else 'exit 101')
                path = '%s:%s' % (self.root / 'stand', os.environ['PATH'])
                self.process = subprocess.Popen(
                    ['unshare', '-rm', 'sh', '-ec', mount + '\nexec "$@"', 'sh', *SH, str(self.script)],
                    start_new_session=True, env=dict(os.environ, PATH=path))
                self.addCleanup(self.end, self.process)
                shown = self.saved_screen()
                self.stop()
                self.assertEqual(self.logs(), [logs or written] * 5)
                # An earlier start's log says nothing about this one.
                self.assertEqual(shown[2], '(no panel)')

    def test_no_link_or_file_in_the_way_is_followed_or_emptied(self):
        victim = self.root / 'victim'
        folder = self.root / 'victims'
        names = ('data/logs/player/startup-last.jsonl', 'data/logs/player/supervisor-last.json',
                 'run/y2/player/process.pid', 'run/y2/player/report-saved', self.MEMORY)

        def start():
            (self.root / 'reborn.log').unlink(missing_ok=True)
            self.told()
            self.exhausted()
            self.stop()
            self.assertEqual(len(self.lines('reborn.log')), 5)
            self.assertEqual(victim.read_text(), 'keep')
        victim.write_text('keep')
        for link in (Path.symlink_to, Path.hardlink_to):
            for name in names:
                path = self.root / name
                path.parent.mkdir(exist_ok=True)
                path.unlink(missing_ok=True)
                if name != names[3]:            # one that is there means: saved in this boot
                    link(path, victim)
            start()
            for name in names[:2]:
                info = (self.root / name).lstat()
                self.assertTrue(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, name)
        # Reading a pipe of that name would hang the start.
        (self.root / names[0]).unlink()
        os.mkfifo(self.root / names[0])
        start()
        folder.mkdir()
        for name in names:
            (folder / name.rsplit('/', 1)[1]).write_text('keep')
        for parent in ('data/logs/player', 'data/logs', 'run/y2/player'):
            with self.subTest(parent):
                path = self.root / parent
                shutil.rmtree(path) if path.is_dir() else path.unlink(missing_ok=True)
                path.symlink_to(folder)
                start()
                self.assertEqual({p.name: p.read_text() for p in folder.iterdir()},
                                 {name.rsplit('/', 1)[1]: 'keep' for name in names})
                path.unlink()

    def test_a_dangling_link_is_no_saved_report(self):
        (self.root / 'run/y2/player').mkdir()
        (self.root / 'run/y2/player/report-saved').symlink_to(self.root / 'made')
        self.assertEqual(self.exhausted()[-2], 'Report: Internal Storage')
        self.assertFalse((self.root / 'made').exists())
        self.assertFalse((self.root / 'run/y2/player/report-saved').is_symlink())

    def no_log_on_data(self):
        """An earlier start's log lies in the way of a new one."""
        path = self.root / 'data/logs/player/startup-last.jsonl'
        path.mkdir(parents=True)
        (path / 'x').write_text('')

    def test_an_old_log_is_not_the_reason_when_none_is_written(self):
        self.no_log_on_data()
        (self.root / self.MEMORY / 'x').mkdir(parents=True)
        self.put('data/reborn/logs/startup-last.jsonl', self.fatal('old') + '\n')
        self.told()
        self.assertEqual(self.exhausted()[1:3], ['The app stopped 5 times.', '(exit 101)'])
        self.assertEqual(self.logs(), ['/dev/null'] * 5)

    def test_a_log_in_memory_is_made_new_and_only_for_root(self):
        self.no_log_on_data()
        path, victim = self.root / self.MEMORY, self.root / 'victim'
        path.parent.mkdir()
        for link in (None, Path.symlink_to, Path.hardlink_to):
            with self.subTest(link):
                (self.root / 'reborn.log').unlink(missing_ok=True)
                victim.write_text('keep')
                path.unlink(missing_ok=True)
                link(path, victim) if link else path.write_text(self.fatal('old') + '\n')
                self.told()
                shown = self.exhausted()
                self.stop()
                self.assertEqual(self.logs(), [self.MEMORY] * 5)
                self.assertEqual(shown[2], '(no panel)')
                self.assertEqual(path.read_text(), self.fatal('no panel') + '\n')
                self.assertEqual(stat.S_IMODE(path.lstat().st_mode), 0o600)
                self.assertEqual(victim.read_text(), 'keep')

    def test_a_log_in_memory_goes_when_a_later_start_has_one_on_data(self):
        self.no_log_on_data()
        self.told(end='rm -rf %s\nexit 101' % (self.root / 'data/logs'))
        self.exhausted()
        self.assertEqual(self.logs(), [self.MEMORY] + ['data/logs/player/startup-last.jsonl'] * 4)
        self.assertFalse((self.root / self.MEMORY).exists())

    # ---- a refused start: the player's files are not its own ------------------------------------------

    def refuse(self, repair='exit 0'):
        """S90reborn's mark is there; `repair` is what data-owner does."""
        self.text_screen()
        self.stay()
        (self.root / 'run/y2/player').mkdir(exist_ok=True)
        self.put('run/y2/player/start-refused', '')
        self.repairs(repair)

    def repairs(self, then):
        path = self.root / 'usr/sbin/y2-platform'
        if not (self.root / 'platform').exists():
            shutil.copy(path, self.root / 'platform')
        self.tool('usr/sbin/y2-platform', '[ "$1" = data-owner ] || exec %s "$@"\necho "$*" >> %s\n%s\n'
                  % (self.root / 'platform', self.root / 'reborn.log', then))

    def change_card(self):
        path = self.root / 'sys/block/mmcblk1'
        path.rmdir() if path.exists() else path.mkdir()

    REFUSED = ["Couldn't Start (R1)", 'Settings not ready.', 'Nothing was deleted.',
               'Report: Internal Storage', 'Connect to a computer.']
    REPAIR = 'data-owner repair player'

    def test_a_refused_start_shows_the_failure_screen_and_starts_no_player(self):
        self.refuse()
        self.begin()
        self.assertEqual(self.saved_screen(), self.REFUSED)
        self.assertLessEqual(max(map(len, self.REFUSED)), 28)
        self.assertEqual(self.lines('reborn.log'), [])
        self.assertEqual(self.lines('killall.log'), ['reborn-splash'])
        self.assertEqual(self.lines('data/logs/player/supervisor-last.json'), ['{"event":"start_refused"}'])
        self.assertIsNone(self.process.poll())
        self.stop()
        # On battery the player still goes off after the wait.
        self.script.write_text(self.script.read_text().replace(' 100000 ]', ' 40 ]'))
        self.begin()
        self.wait(lambda: self.shutdowns() == ['shutdown poweroff --reason service'])
        self.assertEqual(self.lines('reborn.log'), [])

    def test_a_card_change_after_a_refusal_repairs_first_and_then_starts(self):
        self.refuse()
        self.begin()
        self.assertEqual(self.saved_screen(), self.REFUSED)
        self.reborn_exit(0)
        self.change_card()
        self.assertEqual(self.process.wait(timeout=10), 0)
        self.assertEqual(self.lines('reborn.log'), [self.REPAIR, 'run'])
        self.assertFalse((self.root / 'run/y2/player/start-refused').exists())
        # Once the files are right, the player's own failure is named and nothing is repaired again.
        self.refuse()
        self.reborn_exit(101)
        self.begin()
        self.assertEqual(self.saved_screen(), self.REFUSED)
        self.change_card()
        self.wait(lambda: 'The app stopped 5 times.' in self.screen())
        self.change_card()
        self.wait(lambda: len(self.lines('reborn.log')) >= 13)
        self.assertEqual(self.lines('reborn.log'), [self.REPAIR, 'run'] * 2 + ['run'] * 9)

    def test_a_card_change_after_a_refusal_and_a_failed_repair_draws_the_screen_again(self):
        self.refuse('exit 1')
        self.begin()
        self.assertEqual(self.saved_screen(), self.REFUSED)
        for changes in (1, 2):
            self.screens(changes)
            self.change_card()
            self.wait(lambda: len(self.lines('ui.log')) == 1 + 2 * changes)
            time.sleep(.3)
            self.assertEqual(self.lines('ui.log'), ['start reborn-splash', 'stop'] * changes + ['start reborn-splash'])
            self.assertEqual(self.saved_screen(), self.REFUSED)
            self.assertEqual(self.lines('reborn.log'), [self.REPAIR] * changes)
            self.assertTrue((self.root / 'run/y2/player/start-refused').exists())
            self.assertIsNone(self.process.poll())
        self.repairs('exit 0')
        self.change_card()
        self.wait(lambda: 'run' in self.lines('reborn.log'))

    def test_a_repair_that_hangs_ends_with_the_screen_or_a_stop(self):
        self.refuse("trap '' TERM\necho $$ > %s\nwhile :; do sleep 0.1; done" % (self.root / 'hangs'))
        text = self.script.read_text()
        for end in ('screen', 'stop'):
            with self.subTest(end):
                (self.root / 'hangs').unlink(missing_ok=True)
                self.script.write_text(text.replace('-lt 25', '-lt 1') if end == 'screen' else text)
                (self.root / 'ui.log').unlink(missing_ok=True)
                self.begin()
                self.saved_screen()
                self.wait(lambda: len(self.lines('ui.log')) == 1)
                self.change_card()
                self.wait(lambda: self.lines('hangs'))
                if end == 'screen':
                    self.wait(lambda: len(self.lines('ui.log')) == 3, 5)
                    self.assertEqual(self.screen(), self.REFUSED)
                    self.assertIsNone(self.process.poll())
                    self.stop()
                else:
                    self.process.send_signal(signal.SIGTERM)
                    self.assertEqual(self.process.wait(timeout=4), 0)
                self.wait(lambda: not Path('/proc', self.lines('hangs')[0]).exists())
        self.assertNotIn('run', self.lines('reborn.log'))

    def test_an_old_player_that_still_runs_holds_the_repair_back(self):
        self.refuse()
        old = self.root / 'usr/bin/reborn'
        shutil.copy(os.path.realpath('/bin/sh'), old)
        # BusyBox's shell is one by its name only.
        player = subprocess.Popen(['sh', '-c', 'read line'], executable=str(old), stdin=subprocess.PIPE)
        self.addCleanup(player.communicate)
        self.begin()
        self.saved_screen()
        self.wait(lambda: len(self.lines('ui.log')) == 1)
        self.change_card()
        self.wait(lambda: len(self.lines('ui.log')) == 3)
        self.assertEqual(self.lines('reborn.log'), [])
        player.communicate()
        old.unlink()
        self.reborn_exit(0)
        self.change_card()
        self.assertEqual(self.process.wait(timeout=10), 0)
        self.assertEqual(self.lines('reborn.log'), [self.REPAIR, 'run'])

    # ---- copies for the player ------------------------------------------------------------------------

    def looks(self, then='exit 101'):
        """Reborn notes at each start the names in /run/y2 (its own folder may come later), and the mode
        and first line of each copy."""
        self.tool('usr/bin/reborn', 'cd %s\necho run >> %s\n{ echo $(ls -A | grep -vx player)\n'
                  'for f in lastfm-api.json bluetooth-enabled; do\n'
                  '[ -f $f ] && echo "$(stat -c %%a $f) $(head -n 1 $f)" || echo none\ndone; } >> %s\n%s\n'
                  % (self.root / 'run/y2', self.root / 'reborn.log', self.root / 'looks.log', then))

    def looked(self):
        """For each start: the names, the key's copy, the switch's copy."""
        lines = self.lines('looks.log')
        return [tuple(lines[n:n + 3]) for n in range(0, len(lines), 3)]

    def key(self, more=''):
        text = json.dumps({'api_key': KEY, 'shared_secret': KEY + more}) + '\n'
        self.put('usr/share/reborn/lastfm-api.json', text)
        (self.root / 'usr/share/reborn/lastfm-api.json').chmod(0o600)
        return text

    def once(self):
        (self.root / 'looks.log').unlink(missing_ok=True)
        self.looks('exit 0')
        self.begin()
        self.assertEqual(self.process.wait(timeout=10), 0)
        return self.looked()[0]

    def broken(self, command, tool):
        """`command` in the script is a tool that does `tool` instead."""
        self.tool('stand/broken', tool + '\n')
        text = self.script.read_text()
        self.assertIn(command, text)
        self.script.write_text(text.replace(command, str(self.root / 'stand/broken')))

    def holders(self):
        """The files below the root that hold the key."""
        return sorted(str(p.relative_to(self.root)) for p in self.root.rglob('*')
                      if p.is_file() and KEY.encode() in p.read_bytes())

    def test_the_last_fm_key_is_copied_for_the_player(self):
        text = self.key()
        self.assertEqual(self.once(), ('lastfm-api.json', '640 ' + text.strip(), 'none'))
        self.assertEqual((self.root / 'run/y2/lastfm-api.json').read_text(), text)
        # The group comes first, while the file is still root's alone.
        self.assertEqual(self.lines('chgrp.log'), ['991 .lastfm-api.json.tmp 600'])
        source = self.root / 'usr/share/reborn/lastfm-api.json'
        self.assertEqual((source.read_text(), source.stat().st_mode & 0o7777), (text, 0o600))

    def test_without_a_key_there_is_no_copy_and_an_old_one_goes(self):
        source, elsewhere = self.root / 'usr/share/reborn/lastfm-api.json', self.root / 'elsewhere'
        elsewhere.write_text(KEY)
        for name, make in (('none', lambda: None), ('a folder', source.mkdir),
                           ('a link', lambda: (source.rmdir(), source.symlink_to(elsewhere)))):
            with self.subTest(name):
                self.put('run/y2/lastfm-api.json', 'old')
                make()
                self.assertEqual(self.once(), ('', 'none', 'none'))

    def test_the_bluetooth_switch_is_copied(self):
        switch = self.root / 'data/bluetooth/enabled'
        switch.write_text('1\n')
        # Before every attempt: each start changes the switch, the last one takes it away.
        self.looks('case $(wc -l < %s) in 1) echo 0 > %s ;; 2) rm %s ;; esac\nexit 101'
                   % (self.root / 'reborn.log', switch, switch))
        self.exhausted()
        there = 'bluetooth-enabled'
        self.assertEqual(self.looked(), [(there, 'none', '640 1'), (there, 'none', '640 0')] +
                         [('', 'none', 'none')] * 3)
        self.assertEqual(self.lines('chgrp.log'), ['991 .bluetooth-enabled.tmp 600'] * 2)

    def test_a_failed_copy_does_not_stop_the_start(self):
        self.key()
        self.put('data/bluetooth/enabled', '1\n')
        script = self.script.read_text()
        run = self.root / 'run/y2'
        chgrp = str(self.root / 'stand/chgrp')
        self.assertEqual(self.once()[0], 'bluetooth-enabled lastfm-api.json')
        for name, break_it in (
                ('no group', lambda: self.broken(chgrp + ' 991', 'exit 1')),
                ('no mode', lambda: self.broken('chmod 640', 'exit 1')),
                ('no rename', lambda: self.broken('mv "$new"', 'exit 1')),
                ('no reading', lambda: self.broken('cat "$1"', 'head -c 30 "$1"; exit 1'))):
            with self.subTest(name):
                self.script.write_text(script)
                for copy in ('lastfm-api.json', 'bluetooth-enabled'):
                    (run / copy).write_text('old')
                break_it()
                self.assertEqual(self.once(), ('', 'none', 'none'))
                self.assertEqual(self.holders(), ['usr/share/reborn/lastfm-api.json'])
        self.script.write_text(script)
        for name in ('lastfm-api.json', '.lastfm-api.json.tmp'):
            with self.subTest('a folder in the way', name=name):
                (run / name / 'x').mkdir(parents=True)
                names, key, switch = self.once()
                self.assertEqual((key, switch), ('none', '640 1'))
                self.assertEqual(os.listdir(run / name), ['x'])
                self.assertEqual(self.holders(), ['usr/share/reborn/lastfm-api.json'])
                shutil.rmtree(run / name)

    def test_no_link_in_place_of_a_copy_is_followed(self):
        text = self.key()
        victim, folder = self.root / 'victim', self.root / 'victims'
        victim.write_text('keep')
        victim.chmod(0o604)
        folder.mkdir()
        for name in ('lastfm-api.json', '.lastfm-api.json.tmp'):
            for target in (victim, folder, self.root / 'made'):
                with self.subTest(name=name, target=target.name):
                    path = self.root / 'run/y2' / name
                    path.unlink(missing_ok=True)
                    path.symlink_to(target)
                    self.assertEqual(self.once(), ('lastfm-api.json', '640 ' + text.strip(), 'none'))
                    self.assertEqual((victim.read_text(), victim.stat().st_mode & 0o7777), ('keep', 0o604))
                    self.assertEqual(os.listdir(folder), [])
                    self.assertFalse((self.root / 'made').exists())

    @NAMESPACE
    def test_a_half_written_key_does_not_stay(self):
        self.put('data/bluetooth/enabled', '1\n')
        self.key(more='x' * 100000)
        self.looks('exit 0')
        run = self.root / 'run/y2'
        path = '%s:%s' % (self.root / 'stand', os.environ['PATH'])
        self.process = subprocess.Popen(
            ['unshare', '-rm', 'sh', '-ec', 'mount -t tmpfs -o size=32k t %s; echo old > %s/lastfm-api.json\n'
             'exec "$@"' % (run, run), 'sh', *SH, str(self.script)],
            start_new_session=True, env=dict(os.environ, PATH=path))
        self.assertEqual(self.process.wait(timeout=10), 0)
        self.assertEqual(self.looked(), [('bluetooth-enabled', 'none', '640 1')])

    def test_a_stop_while_the_key_is_copied_leaves_no_part(self):
        self.key()
        self.tool('stand/chgrp', 'echo "$2" >> %s\nkill -TERM $PPID\n' % (self.root / 'chgrp.log'))
        self.looks('exit 0')
        self.begin()
        self.assertEqual(self.process.wait(timeout=10), 0)
        self.assertEqual(len(self.lines('chgrp.log')), 1)
        self.assertEqual(self.lines('reborn.log'), [])
        self.assertEqual(os.listdir(self.root / 'run/y2'), [])

    def test_the_key_is_in_no_output(self):
        self.key()
        self.text_screen()
        self.stay()
        self.looks('cat /proc/$$/cmdline /proc/$$/environ /proc/$PPID/cmdline /proc/$PPID/environ >> %s\n'
                   'echo failed >&2\nexit 101' % (self.root / 'process.log'))
        # looks.log holds it on purpose: what the player could read.
        allowed = ['looks.log', 'run/y2/lastfm-api.json', 'usr/share/reborn/lastfm-api.json']
        for name, holders in (('copied', allowed), ('failed', allowed[2:])):
            with self.subTest(name):
                (self.root / 'looks.log').unlink(missing_ok=True)
                if name == 'failed':
                    self.broken(str(self.root / 'stand/chgrp') + ' 991', 'echo "$*" >&2; exit 1')
                with open(self.root / 'output.log', 'wb') as output:
                    # Traced, as somebody looking for a fault would run it.
                    self.process = subprocess.Popen([*SH, '-x', str(self.script)], start_new_session=True,
                                                    stdout=output, stderr=output)
                self.addCleanup(self.end, self.process)
                self.saved_screen()
                self.stop()
                self.assertIn(b'lastfm-api.json', (self.root / 'output.log').read_bytes())
                self.assertEqual(self.holders(), holders)

    # ---- S90reborn ------------------------------------------------------------------------------------

    def service(self, action='start'):
        """S90reborn below the root; the exit status."""
        self.put('data/.y2data-schema', '1\n')
        self.tool('stand/mountpoint', 'exit 0\n')
        self.tool('stand/start-stop-daemon', 'echo "$*" >> %s\n' % (self.root / 'daemon.log'))
        text = S90.read_text()
        for path in ('/data', '/run', '/usr/libexec', '/usr/bin/reborn', '/usr/sbin/y2-platform', '/dev/kmsg',
                     '/etc/y2linux'):
            text = text.replace(path, str(self.root) + path)
        self.tool('stand/chown', 'exit 0\n')
        for name in ('mountpoint', 'start-stop-daemon', 'chown'):
            text = text.replace(name + ' ', str(self.root / 'stand' / name) + ' ')
        self.put('S90', text)
        return subprocess.run(SH + [str(self.root / 'S90'), action], timeout=10, capture_output=True).returncode

    def test_the_service_makes_the_folders_and_names_the_supervisor(self):
        self.assertEqual(self.service(), 0)
        self.assertEqual(self.service('stop'), 0)
        pid = '-p %s/run/y2/player/supervisor.pid' % self.root
        started, stopped = self.lines('daemon.log')
        self.assertIn(pid, started)
        self.assertIn(pid, stopped)
        for name in ('run/y2/player', 'data/logs/player'):
            self.assertEqual((self.root / name).stat().st_mode & 0o7777, 0o700, name)
        self.assertEqual(os.listdir(self.root / 'run/reborn'), [])

    def test_the_service_starts_without_the_log_folder(self):
        logs, elsewhere = self.root / 'data/logs', self.root / 'elsewhere'
        elsewhere.mkdir()
        elsewhere.chmod(0o755)
        for name, make in (('file', lambda: (logs / 'player').write_text('keep')),
                           ('link', lambda: (logs / 'player').symlink_to(elsewhere)),
                           ('logs link', lambda: (shutil.rmtree(logs), logs.symlink_to(elsewhere)))):
            with self.subTest(name):
                make()
                self.assertEqual(self.service(), 0)
                self.assertIn('run/y2/player/supervisor.pid', self.lines('daemon.log')[-1])
                self.assertEqual(os.listdir(elsewhere), [])
                self.assertEqual(elsewhere.stat().st_mode & 0o7777, 0o755)
                if name != 'logs link':
                    (logs / 'player').unlink()

    def test_the_service_never_uses_a_linked_run_folder(self):
        elsewhere = self.root / 'elsewhere'
        elsewhere.mkdir()
        (self.root / 'run/y2/player').symlink_to(elsewhere)
        self.assertEqual(self.service(), 1)
        self.assertEqual(self.lines('daemon.log'), [])


if __name__ == '__main__':
    unittest.main()
