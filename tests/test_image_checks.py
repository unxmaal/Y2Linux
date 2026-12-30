"""The checks inside the image build: their stages, their stamps and the root's own check."""
import fnmatch
import os
import io
import json
from pathlib import Path
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
import unittest.mock

from tests.release_fixture import NO_UPDATES as UPDATES
from tests.test_image_dockerfile import IMAGE, stages, text_of
from tools.image.helpers import check_root
from tools.update import parts

# Every stage that checks and the stamp it leaves; output and package keep them under these names.
STAMPS = {
    'env-check': ('/env-checked', 'environment'),
    'observer-test': ('/observer-selftest', 'observer-selftest'),
    'kernel-check': ('/kernel-check', 'kernel-config'),
    'quality-test': ('/quality-test', 'quality'),
    'platform-test': ('/stamp/platform-test', 'platform'),
    'reborn-test': ('/stamp/reborn-test', 'reborn'),
    'root-test': ('/root-test', 'root'),
}


def declares_test_run_before_its_run(stage):
    words = [(word, rest.strip()) for word, rest in stages()[stage][1]]
    runs = [at for at, (word, _) in enumerate(words) if word == 'RUN']
    return ('ARG', 'TEST_RUN=') in words[:runs[-1]] if runs else False


def needs(stage):
    """Every stage that must be finished before this one is."""
    known, found, left = stages(), set(), [stage]
    while left:
        base, words = known[left.pop()]
        text = '\n'.join(rest for _, rest in words)
        for name in {base, *re.findall(r'\bfrom=([\w-]+)', text)} & known.keys() - found:
            found.add(name)
            left.append(name)
    return found


class Stamps(unittest.TestCase):
    def test_output_and_package_copy_every_stamp(self):
        for target in ('output', 'package'):
            for stage, (path, name) in STAMPS.items():
                with self.subTest(target=target, stage=stage):
                    self.assertRegex(text_of(target), re.escape(
                        f'--from={stage} {path} /checks/{name}') + r'(\n|$)')

    def test_with_a_package_its_stage_is_made_beside_the_checks(self):
        # Its copies took a minute after everything else. What is written stays output's: the one file
        # copied on top is a stamp output has from the same check.
        base, words = stages()['output-and-package']
        self.assertEqual(base, 'output')
        self.assertEqual(words, [('COPY', '--link --from=package /checks/root /checks/root')])
        self.assertNotIn('package', needs('output'))

    def test_every_check_stage_is_one_of_them(self):
        found = {name for name in stages() if name.endswith(('-check', '-test'))}
        self.assertEqual(found, set(STAMPS))

    def test_what_runs_beside_them_does_not_wait_for_a_check(self):
        # A build stage that needed a stamp would wait for the tests; a test that needed the root
        # would find a fault only after it.
        for stage in ('rootfs', 'images'):
            self.assertFalse(needs(stage) & set(STAMPS), stage)
        for stage in ('platform-test', 'reborn-test'):
            self.assertFalse(needs(stage) & {'codecs', 'kernel', 'platform', 'rootfs'}, stage)
            self.assertFalse(needs(stage) & set(STAMPS), stage)

    def test_the_short_ones_run_before_the_twelve_are_shared_out(self):
        self.assertEqual(needs('early') & set(STAMPS), {'env-check', 'observer-test', 'kernel-check'})
        self.assertFalse(needs('early') & {'codecs', 'rust'})
        # With the few jobs of Reborn's check it took a quarter of an hour, and that check waited.
        self.assertIn('ffmpeg-host', needs('early'))
        # The one other short step beside the branches waits for one of them.
        self.assertIn('small', needs('programs'))

    def test_the_package_takes_no_stamp(self):
        self.assertNotIn('/checks', (IMAGE / 'helpers/package.sh').read_text())

    def test_every_check_runs_again_when_asked(self):
        for stage in STAMPS:
            with self.subTest(stage):
                self.assertTrue(declares_test_run_before_its_run(stage))


class CargoTest(unittest.TestCase):
    """helpers/cargo_test.sh SECONDS ARGUMENTS: cargo test, with what failed said last."""
    def run_helper(self, cargo, seconds='20', timeout=None):
        with tempfile.TemporaryDirectory() as folder:
            if timeout:
                (Path(folder) / 'timeout').write_text('#!/bin/sh\n' + timeout)
                (Path(folder) / 'timeout').chmod(0o755)
            program = Path(folder) / 'cargo'
            # --config, which gives cargo its runner, is told to a fake one as RUNNER.
            program.write_text('#!/bin/sh\n[ "$2" != --config ] || { RUNNER=$3; shift 3; set -- '
                               'test "$@"; }\n' + cargo)
            program.chmod(0o755)
            return subprocess.run(
                ['sh', str(IMAGE / 'helpers/cargo_test.sh'), seconds, '--locked', '-j6'],
                env={'PATH': f'{folder}:/usr/bin:/bin', 'TMPDIR': folder,
                     'BESIDE': os.environ.get('BESIDE', '')}, text=True,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def test_a_pass_is_a_pass(self):
        done = self.run_helper('echo "ran $*"\n')
        self.assertEqual((done.returncode, done.stdout),
                         (0, 'ran test --no-run --locked -j6\nran test --locked -j6\n'))

    def test_it_compiles_niced_and_runs_the_tests_at_its_own_priority(self):
        own = os.nice(0)
        done = self.run_helper('echo "$2 $(nice)"\n')
        self.assertEqual(done.stdout, f'--no-run {min(own + 10, 19)}\n--locked {own}\n')

    def test_the_failed_tests_are_said_last(self):
        done = self.run_helper("""cat <<X
test clock::utc ... FAILED
thread 'clock::utc' (12) panicked at src/clock.rs:383:9:
wrong zone
test other ... ok
error: 1 target failed:
X
exit 101
""")
        self.assertEqual(done.returncode, 1)
        said = done.stdout.split('cargo test failed (101):\n')[1]
        self.assertEqual(said, "test clock::utc ... FAILED\nthread 'clock::utc' (12) panicked at "
                         "src/clock.rs:383:9:\nwrong zone\n")

    # What cargo does with the test programs a and b: says each and gives it to the runner.
    PROGRAMS = """[ "$2" != --no-run ] || exit 0
later=$(echo "$RUNNER" | tr -d "[]'" | cut -d, -f2,3 | tr , ' ')
cd %(folder)s/sub
for name in a b; do
    echo "     Running unittests src/$name.rs ($name-1)"
    env "ONE-$name=x  y'z" sh $later "%(folder)s/$name" --skip 'c d'
done
"""

    def run_programs(self, a, b, beside='2', seconds='20', cargo=PROGRAMS):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder) / 'sub').mkdir()
            for name, text in (('a', a), ('b', b)):
                (Path(folder) / name).write_text('#!/bin/sh\n' + text)
                (Path(folder) / name).chmod(0o755)
            with unittest.mock.patch.dict(os.environ, {'BESIDE': beside}):
                done = self.run_helper(cargo % {'folder': folder}, seconds)
            return done, done.stdout.replace(folder, '')

    def test_each_program_runs_as_cargo_would_have_started_it(self):
        say = 'echo "$0|$(pwd)|$#|$2|$(tr "\\0" "\\n" < /proc/$$/environ | grep ^ONE-)"\n'
        done, said = self.run_programs(say, say)
        self.assertEqual(done.returncode, 0, said)
        self.assertEqual(said.count("/a|/sub|2|c d|ONE-a=x  y'z\n"), 1, said)
        self.assertEqual(said.count("/b|/sub|2|c d|ONE-b=x  y'z\n"), 1, said)

    def test_programs_run_beside_each_other_and_their_lines_stay_together(self):
        # Each waits for the other: one after the other they would never end.
        wait = 'echo {0}1; : > {0}; until [ -e {1} ]; do sleep 0.05; done; echo {0}2\n'
        done, said = self.run_programs(wait.format('a', 'b'), wait.format('b', 'a'))
        self.assertEqual(done.returncode, 0, said)
        self.assertIn('a1\na2\n', said)
        self.assertIn('b1\nb2\n', said)

    def test_one_that_fails_fails_the_step_and_the_other_still_runs(self):
        bad = 'echo "test x::y ... FAILED"; exit 101\n'
        good = 'echo "test z ... ok"\n'
        for pair in ((bad, good), (good, bad)):
            done, said = self.run_programs(*pair)
            self.assertEqual(done.returncode, 1, said)
            self.assertIn('test z ... ok', said)
            self.assertIn('test x::y ... FAILED', said.split('cargo test failed (101):\n')[1])

    def test_one_that_dies_without_a_word_fails_the_step(self):
        done, said = self.run_programs('kill -SEGV $$\n', 'echo fine\n')
        self.assertEqual(done.returncode, 1, said)
        self.assertRegex(said.split('cargo test failed')[1], r'test program ended with \d+: /a')

    def test_one_that_hangs_is_named(self):
        done, said = self.run_programs('echo began; exec sleep 30\n', 'echo fine\n', seconds='2')
        self.assertEqual(done.returncode, 1, said)
        self.assertIn('began\n', said)
        self.assertIn('fine\n', said)
        self.assertIn('test program ended with never: /a', said)
        self.assertIn('stopped after 2 seconds: a test hangs', said)

    def test_a_program_cargo_named_and_did_not_hand_over_fails(self):
        cargo = self.PROGRAMS + 'echo "     Running unittests src/c.rs (c-1)"\n'
        done, said = self.run_programs('echo a\n', 'echo b\n', cargo=cargo)
        self.assertEqual(done.returncode, 1, said)
        self.assertIn('cargo named 3 test programs, 2 were run', said)

    def test_a_test_that_skips_itself_fails(self):
        done = self.run_helper('[ "$2" = --no-run ] || '
                               'echo "a_b SKIPPED, it needs a range of users: none"\n')
        self.assertEqual(done.returncode, 1)
        self.assertTrue(done.stdout.endswith('not left out by name:\na_b SKIPPED, it needs a '
                                             'range of users: none\n'), done.stdout)

    def test_a_build_that_does_not_compile_fails(self):
        done = self.run_helper('echo "error[E0308]: mismatched types"\nexit 101\n')
        self.assertEqual(done.returncode, 1)
        self.assertTrue(done.stdout.endswith('(101):\nerror[E0308]: mismatched types\n'))
        self.assertEqual(done.stdout.count('E0308'), 2, 'compiled once, then said at the end')

    def test_a_test_that_hangs_ends_the_build(self):
        done = self.run_helper('echo "test a ... ok"\nexec sleep 30\n', '1')
        self.assertEqual(done.returncode, 1)
        self.assertIn('stopped after 1 seconds: a test hangs', done.stdout)

    def test_a_hang_is_named_with_busyboxs_timeout_too(self):
        # That one becomes the program and is ended by its child: 143, a SIGTERM like any other.
        busybox = ('shift 2; limit=$1; shift; me=$$\n'
                   '(sleep $limit; kill -TERM $me) >/dev/null 2>&1 &\nexec "$@"\n')
        done = self.run_helper('echo "test a ... ok"\nexec sleep 30\n', '1', busybox)
        self.assertEqual(done.returncode, 1)
        self.assertIn('failed (143)', done.stdout)
        self.assertIn('stopped after 1 seconds: a test hangs', done.stdout)

    def test_another_signal_is_no_hang(self):
        for signal, status in (('TERM', 143), ('KILL', 137)):
            with self.subTest(signal):
                done = self.run_helper(f'kill -{signal} $$\n')
                self.assertEqual(done.returncode, 1)
                self.assertIn(f'failed ({status})', done.stdout)
                self.assertNotIn('a test hangs', done.stdout)

    def test_both_stages_use_it(self):
        for stage in ('platform-test', 'reborn-test'):
            with self.subTest(stage):
                text = text_of(stage)
                self.assertNotIn('cargo test ', text)
                self.assertRegex(text, r'cargo_test\.sh \d+ --offline --locked')


class KernelAndQuality(unittest.TestCase):
    def test_the_kernel_configuration_is_checked_as_the_build_left_it(self):
        text = text_of('kernel-check')
        self.assertIn('--from=kernel-out /.config', text)
        self.assertIn('check_config.py /in/.config', text)

    def test_the_quality_limits_see_both_trees(self):
        text = text_of('quality-test')
        for part in ('platform/crates', '--from=reborn app $REBORN/app/',
                     '--from=reborn crates $REBORN/crates/', 'code-quality-baseline.json',
                     # The folder of the allowance, not a pattern: with no match BuildKit sends no
                     # folder either and stops, and Reborn itself has no such file.
                     '--from=reborn tools $REBORN/tools/',
                     'python3 $PROJECT/tools/development/code-quality.py'):
            self.assertIn(part, text)


class Platform(unittest.TestCase):
    def test_format_lint_tests_and_recorded_cases(self):
        text = text_of('platform-test')
        for part in ('cargo fmt --all --check', '-- -D warnings', 'cargo_test.sh',
                     'Y2_PLATFORM_RUST=', 'umask 022', 'type=tmpfs,target=/tmp,size=1g',
                     'type=tmpfs,target=$PROJECT/platform/target', 'from=rust,'):
            self.assertIn(part, text)
        for module in ('differential', 'argparse', 'devices', 'observation', 'power_rpc',
                       'reports', 'suspend'):
            self.assertIn(f'tests/test_platform_{module}.py', text)

    def test_other_modules_do_not_run_it_again(self):
        # Ten minutes for each change of a file the step only had to count.
        copied = [rest for word, rest in stages()['platform-test'][1]
                  if word == 'COPY' and '--from=proj' in rest]
        paths = {part for rest in copied for part in rest.split() if part.startswith('tests')}
        self.assertTrue(paths)
        for path in paths:
            self.assertRegex(path, r'^tests/(test_)?platform_')
        self.assertNotIn('tests.test_runner_inventory', text_of('platform-test'))
        # They run where a run takes seconds.
        quality = text_of('quality-test')
        self.assertIn('tests.test_runner_inventory tests.test_platform_gate', quality)
        self.assertRegex(quality, r'COPY --parents --from=proj [^$]*\btests/test_\*\.py ')

    def test_nothing_is_skipped_without_a_word(self):
        text = text_of('platform-test')
        self.assertIn('Y2_ALL_TESTS=1', text)
        self.assertLessEqual({'mtools', 'e2fsprogs', 'dosfstools'}, set(text_of('test-base').split()))
        # Of the recorded cases only the ones that need a user namespace may say skipped.
        self.assertIn("grep -v 'no user namespace'", text)
        self.assertIn('test_daemon_and_clients_match_the_golden',
                      (IMAGE / 'Dockerfile').read_text())
        # Every other golden on disk is compared, or the step fails; the log says how many.
        self.assertIn('tests/platform_recorded.py --without power/power-conversation ', text)
        self.assertIn("grep 'recorded cases compared' /tmp/cases.log", text)

    def test_the_tests_for_root_run_as_root(self):
        text = text_of('platform-test')
        self.assertIn('Y2_ROOT_TESTS=1', text)
        # The stock firmware is given to no step; no step has real-time priority.
        stock = 'the_real_stock_system_image'
        self.assertEqual(re.findall(r'--skip (\w+)', text),
                         [stock, stock, 'the_started_program_is_991_without_capabilities'])
        self.assertRegex(text, r'y2-platform the_started_program_is_991_without_capabilities')

    def test_every_program_keeps_to_the_steps_share(self):
        text = text_of('platform-test')
        self.assertIn('jobs=$(sh /usr/local/lib/check_jobs.sh platform-test)', text)
        self.assertEqual(set(re.findall(r'-j(\S+)', text)), {'$jobs'})
        self.assertIn('export BESIDE=4 RUST_TEST_THREADS=4\n', text)
        self.assertIn('taskset -c 0-$((jobs - 1)) python3 tests/platform_recorded.py', text)


class Reborn(unittest.TestCase):
    def test_format_lint_tests_and_the_share_page(self):
        text = text_of('reborn-test')
        for part in ('cargo fmt --all --check', '-- -D warnings', 'cargo_test.sh',
                     'share/tests/page.test.mjs', 'umask 022', 'from=rust,',
                     'type=tmpfs,target=$REBORN/target', '--from=ffmpeg-host /ffmpeg'):
            self.assertIn(part, text)
        self.assertIn('jobs=$(sh /usr/local/lib/check_jobs.sh reborn-test)', text)
        self.assertEqual(set(re.findall(r'-j(\S+)', text)), {'$jobs'})

    def test_what_a_step_cannot_have_is_left_out_by_name(self):
        text = text_of('reborn-test')
        self.assertIn('REBORN_ALL_TESTS=1', text)
        card = ['a_case_only_rename_is_not_a_taken_name', 'a_card_that_fills_up_is_told_at_once',
                'a_full_card_takes_the_copies_before_a_save_fails']
        users = ['install_as_root_gives_state_to_user_990',
                 'state_folder_belongs_to_user_990_when_root', 'a_full_disk_does_not_stop_the_app',
                 'app_runs_as_user_990_and_nothing_more', 'limits_apply_as_user_990',
                 'app_as_user_990_dies_with_the_thread_that_started_it',
                 'a_file_can_be_given_to_user_990',
                 'install_as_root_gives_state_to_a_user_of_its_own',
                 'state_folder_belongs_to_a_user_of_its_own_when_root']
        # The last is one cargo cannot start as it needs: run by itself, and must have run.
        self.assertEqual(re.findall(r'--skip (\w+)', text),
                         ['playback', *card, *users, 'no_signal_is_ignored_or_blocked'])
        self.assertIn('--exact no_signal_is_ignored_or_blocked', text)
        self.assertIn("grep -q '1 passed'", text)

    def test_the_sounds_tests_run_alone_and_all_others_after_them(self):
        # The same words chosen and left out: a test is in one of the two, whatever it is called.
        text = text_of('reborn-test')
        self.assertEqual(re.findall(r'^((?:\w+=\S+ )*)tests (\S+ ?\S*)', text, re.M),
                         [('RUST_TEST_THREADS=2 ', 'playback::'),
                          ('BESIDE=4 RUST_TEST_THREADS=4 ', '--skip playback::')])
        self.assertEqual(text.count('cargo_test.sh 1800 '), 1)
        self.assertIn('--workspace --no-fail-fast -j$jobs -- "$@"; }\n', text)

    def test_what_the_launchers_tests_start_is_there(self):
        packages = text_of('test-base').split()
        self.assertLessEqual({'busybox', 'openssl', 'curl', 'zbar-tools'}, set(packages))

    def test_temporary_files_are_on_a_disk(self):
        # One of the launcher's tests depends on the order of a folder on ext4.
        text = text_of('reborn-test')
        self.assertIn('TMPDIR=/var/tmp/reborn\n', text)
        self.assertNotIn('target=/var', text)
        self.assertIn('rm -rf /var/tmp/reborn\n', text)

    def test_ffmpeg_is_the_locked_archive(self):
        text = text_of('ffmpeg-host')
        self.assertIn('ARCHIVE_SHA256', text)

    def test_the_fonts_are_the_images(self):
        text = text_of('reborn-test')
        self.assertIn('--from=dl y2-font-noto-*', text)
        self.assertIn('tools/development/test-fonts.py', text)

    def test_ffmpeg_can_decode_png(self):
        # configure leaves the decoder out without a word where zlib's headers are missing.
        self.assertEqual(stages()['ffmpeg-host'][0], 'test-base')
        self.assertIn('zlib1g-dev', text_of('test-base'))
        self.assertIn('CONFIG_PNG_DECODER 1', text_of('ffmpeg-host'))

    def test_ffmpeg_is_checked_before_it_is_unpacked(self):
        text = text_of('ffmpeg-host')
        self.assertIn('sha256sum -c', text)


NAMES = {'WIFI.defaults'}
LINK = 'lib/firmware/mediatek/mt6582'
APTX = 'usr/lib/libfreeaptx.so.0.2.2'
INDEX = {'needs_index': True, 'index_url': 'https://x.invalid/i', 'release_url': 'https://x.invalid/{tag}'}
PLAYER = {'usr/bin/reborn': '\0/run/mogrix/appd.sock\0'}


def edition(variant, carries=()):
    return {check_root.VERSIONS: json.dumps({'edition': variant, 'carries': list(carries)})}


class Root(unittest.TestCase):
    def test_the_script_that_ends_the_root_has_every_file_it_reads(self):
        script = (IMAGE.parents[1] / 'buildroot/board/y2/post-build-production.sh').read_text()
        read = sorted(set(re.findall(r'\$project/([\w./-]+)', script)))
        self.assertIn('tools/production/codec_manifest.py', read)
        copied = [word for line in re.findall(r'^COPY .*--from=proj (.*)$',
                                              re.sub(r'\\\n\s*', '', text_of('rootfs')), re.MULTILINE)
                  for word in line.split()]
        self.assertEqual([name for name in read
                          if not any(name == at or name.startswith(at + '/') for at in copied)], [])

    def failures(self, variant, files=(), link='/data/firmware/mt6582'):
        carries = [part for part, path in parts.PARTS.items() if any(fnmatch.fnmatchcase(n, path) for n in files)]
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'rootfs.tar'
            with tarfile.open(path, 'w') as tar:
                for name, text in {**UPDATES, **edition(variant, carries)}.items():
                    entry = tarfile.TarInfo('./' + name)
                    entry.size = len(text)
                    tar.addfile(entry, io.BytesIO(text.encode()))
                for name in files:
                    text = PLAYER[name] if name in PLAYER else ''
                    entry = tarfile.TarInfo('./' + name)
                    entry.size = len(text)
                    tar.addfile(entry, io.BytesIO(text.encode()))
                if link:
                    entry = tarfile.TarInfo('./' + LINK)
                    entry.type, entry.linkname = tarfile.SYMTYPE, link
                    tar.addfile(entry)
            return check_root.failures(path, variant, NAMES)

    def root(self, contents, variant='public'):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = Path(folder.name) / 'rootfs.tar'
        with tarfile.open(path, 'w') as tar:
            for name, text in {**UPDATES, **edition(variant), **contents}.items():
                if text is None:
                    continue
                entry = tarfile.TarInfo('./' + name)
                entry.size = len(text)
                tar.addfile(entry, io.BytesIO(text.encode()))
            entry = tarfile.TarInfo('./' + LINK)
            entry.type, entry.linkname = tarfile.SYMTYPE, '/data/firmware/mt6582'
            tar.addfile(entry)
        return path

    def test_each_variant_as_it_should_be(self):
        self.assertEqual(self.failures('public'), [])
        self.assertEqual(self.failures('private', [APTX]), [])

    def test_a_radio_file_fails(self):
        for name in ('lib/firmware/WIFI.defaults', 'lib/firmware/WIFI_RAM_CODE_6582',
                     'etc/WMT_SOC.cfg', 'lib/firmware/mt6627_fm_v1_patch.bin'):
            with self.subTest(name):
                found = self.failures('public', [name])
                self.assertEqual(found, [f'MediaTek radio file in the root: {name}'])

    def test_the_link_to_the_owners_firmware(self):
        for link in (None, '/elsewhere'):
            self.assertIn(LINK, self.failures('public', link=link)[0])

    def test_libfreeaptx_by_variant(self):
        self.assertIn(APTX, self.failures('public', [APTX])[0])
        self.assertIn('private', self.failures('private')[0])
        # Kconfig's or a plugin's name alone is not the library.
        self.assertTrue(self.failures('private', ['usr/share/freeaptx.txt']))

    def test_a_key_file_in_the_public_variant_is_named_and_its_value_is_not(self):
        for name in ('usr/share/reborn/lastfm-api.json', 'usr/share/y2linux/report-upload.json'):
            # Whatever is in it: the file has no business there.
            for text in ('', 'MADE-UP-VALUE'):
                with self.subTest(name, text=text):
                    root = {name: text, **edition('public', ['lastfm' if 'lastfm' in name else 'reports'])}
                    self.assertEqual(check_root.failures(self.root(root), 'public', NAMES),
                                     [f'key file in the public variant: {name}'])

    def test_a_key_under_another_name_is_found_by_its_form(self):
        lastfm = '{"api_key": "%s", "shared_secret": "%s"}' % ('deadbeef' * 4, 'feedc0de' * 4)
        report = '{\n  "upload_key":"MADE-UP-upload-key-0000000000000000"\n}'
        for text in (lastfm, report, '\0binary\xff' + lastfm + '\0'):
            found = check_root.failures(self.root({'etc/other.conf': text}), 'public', NAMES)
            self.assertEqual(found, ['key in the public variant: etc/other.conf'])
        for text in (lastfm.replace('d', 'x'), '{"upload_key": ""}', '{"api_key": "' + 'ab' * 16 + '"}'):
            self.assertEqual(check_root.failures(self.root({'etc/other.conf': text}), 'public', NAMES), [])

    def test_no_updates_before_the_forks_key_is_trusted(self):
        capabilities, channel, trust = UPDATES
        said = {capabilities: f'{capabilities}: ota is enabled',
                channel: f'{channel}: it names a place for updates'}
        key = {'id': 'unxmaal-release-1', 'purpose': 'release', 'status': 'active'}
        ours = json.dumps({'keys': [*json.loads(UPDATES[trust])['keys'], key]})
        offers = [(capabilities, {'capabilities': {'ota': {'enabled': True}}})]
        offers += [(channel, {'name': 'none', field: value}) for field, value in (
            ('manifest_url', 'https://x.invalid/m'), ('index_url', 'https://x.invalid/i'),
            ('release_url', 'https://x.invalid/{tag}'), ('sources', [{'id': 'fork', 'key_id': 'unxmaal-release-1', **INDEX}]))]
        for name, offer in offers:
            with self.subTest(name, offer=offer):
                root = {name: json.dumps(offer)}
                self.assertEqual(check_root.failures(self.root(root), 'public', NAMES), [
                    f'{said[name]}, but {trust} holds no active release key of the fork'])
                self.assertEqual(check_root.failures(self.root({**root, trust: ours}), 'public', NAMES), [])
        # Upstream's keys, a development key and a revoked one are not the fork's release key.
        for change in ({'id': 'platform-v2-release'}, {'purpose': 'development'}, {'status': 'revoked'}):
            with self.subTest(change=change):
                other = json.dumps({'keys': [{**key, **change}]})
                self.assertEqual(len(check_root.failures(
                    self.root({channel: '{"sources": [1]}', trust: other}), 'public', NAMES)), 1)

    def test_every_source_of_updates_has_a_key_the_image_trusts(self):
        capabilities, channel, trust = UPDATES
        key = {'id': 'unxmaal-release-1', 'purpose': 'release', 'status': 'active'}
        for wrong, source in ((False, {'id': 'fork', 'key_id': key['id'], **INDEX}), (True, {'id': 'fork'}),
                              (True, {'id': 'fork', 'key_id': 'nobody'}), (True, {'id': 'fork', 'key_id': 'old'})):
            root = {channel: json.dumps({'sources': [source]}),
                    trust: json.dumps({'keys': [key, {**key, 'id': 'old', 'status': 'revoked'}]})}
            self.assertEqual(check_root.failures(self.root(root), 'public', NAMES), [
                f'{channel}: the source fork names no active key of {trust}'] * wrong)

    def test_the_root_says_which_edition_it_is(self):
        for said in ('{"edition": "private", "carries": []}', '{"carries": []}', '{"edition": true, "carries": []}'):
            found = check_root.failures(self.root({check_root.VERSIONS: said}), 'public', NAMES)
            self.assertEqual(found, [f'{check_root.VERSIONS} does not say that this is the public edition'])

    def test_music_sync_is_not_for_the_public(self):
        name = 'usr/bin/ponticello-pull'
        self.assertEqual(self.failures('public', [name]), [f'music sync in the public variant: {name}'])
        self.assertEqual(self.failures('private', [APTX, name]), [])

    def test_the_forks_source_always_has_an_index(self):
        _, channel, trust = UPDATES
        keys = [{'id': 'unxmaal-release-1', 'purpose': 'release', 'status': 'active'},
                {'id': 'platform-v1-release', 'purpose': 'release', 'status': 'active'}]
        urls = {'index_url': 'https://x.invalid/releases.json', 'release_url': 'https://x.invalid/{tag}/manifest.json'}
        for key, more, right in (('unxmaal-release-1', {'needs_index': True, **urls}, True),
                                 ('unxmaal-release-1', urls, False), ('unxmaal-release-1', {'needs_index': 1, **urls}, False),
                                 ('unxmaal-release-1', {'needs_index': True}, False), ('platform-v1-release', urls, True)):
            with self.subTest(key, more=more):
                root = {channel: json.dumps({'sources': [{'id': 'one', 'key_id': key, **more}]}),
                        trust: json.dumps({'keys': keys})}
                self.assertEqual(check_root.failures(self.root(root), 'public', NAMES), [
                    f'{channel}: the source one does not say that it always has an index'] * (not right))

    def test_the_root_says_what_it_carries(self):
        launcher = 'usr/sbin/mogrix-appd'
        for carries, right in ((['launcher', 'aptx'], True), (['aptx'], False), ([], False), (None, False),
                               (['launcher', 'aptx', 'lastfm'], False)):
            root = {check_root.VERSIONS: json.dumps({'edition': 'private', 'carries': carries}), APTX: '', launcher: '',
                    **PLAYER}
            self.assertEqual(check_root.failures(self.root(root), 'private', NAMES), [
                f"{check_root.VERSIONS} does not say that this root carries ['launcher', 'aptx']"] * (not right))

    def test_the_app_launcher_and_apps_are_not_for_the_public(self):
        no = 'app launcher or app in the public variant: '
        for name in ('usr/sbin/mogrix-appd', 'usr/share/Mogrix/app-key.pub', 'data/mogrix/apps/x/current/app.json'):
            self.assertIn(no + name, self.failures('public', [name]))
            self.assertEqual(self.failures('private', [APTX, name, *PLAYER]), [] if 'sbin' in name else [
                'the player opens apps, but the root is without the app launcher'])
        # The launcher's code in the player, a launcher under another name, a package of an app, an app itself.
        for text in ('\0crates/mogrix-apphost/src/sys.rs\0', '\0/run/mogrix/appd.sock', '\0/usr/share/mogrix/k',
                     '#!/bin/sh\ncommand -v mogrix-app >/dev/null || exit 1\n', '\x7fELF\0MOGRIX_FB_FD\0'):
            with self.subTest(text):
                self.assertEqual(check_root.failures(self.root({'usr/bin/other': text}), 'public', NAMES),
                                 [no + 'usr/bin/other'])
        users = {'etc/passwd': 'root:x:0:0::/root:/bin/sh\nmogrix:x:990:990::/:/bin/false\n'}
        self.assertEqual(check_root.failures(self.root(users), 'public', NAMES), [no + 'etc/passwd'])

    def test_what_the_platform_says_about_a_launcher_is_no_launcher(self):
        # The full reset and the supervisor know the launcher's service by name, in every image.
        plan = 'platform/crates/y2-platform/src/commands/reports/maintenance/plan.rs'
        supervise = 'buildroot/board/y2/production-overlay/usr/libexec/y2/platform-supervise'
        for source in (plan, supervise):
            text = (IMAGE.parents[1] / source).read_text()
            self.assertIn('mogrix-appd', text)
            self.assertEqual(check_root.failures(self.root({'usr/bin/x': text.encode().decode('latin-1')}),
                                                 'public', NAMES), [])

    def test_what_says_whether_there_are_updates_must_be_readable(self):
        for name in UPDATES:
            for text in (None, '', '[]', '{'):
                with self.subTest(name, text=text):
                    found = check_root.failures(self.root({name: text}, 'private'), 'private', NAMES)
                    self.assertIn(f'{name} cannot be read, so it is not known whether the image '
                                  'offers updates', found)

    def test_this_tree_offers_no_updates_or_has_the_key(self):
        project = IMAGE.parents[1]
        sources = ('platform/capabilities.json', 'tools/update/channel.json', 'tools/update/trust.json')
        root = {name: (project / source).read_text() for name, source in zip(UPDATES, sources)}
        self.assertEqual(check_root.failures(self.root(root), 'public', NAMES), [])

    def test_the_forks_own_key_may_only_go_forward(self):
        keys = json.loads((IMAGE.parents[1] / 'tools/update/trust.json').read_text())['keys']
        ours = [key for key in keys if key['id'].startswith(check_root.FORK_KEY)]
        # Upstream's newest release when this fork began is 22900.
        self.assertEqual([(key['purpose'], key['status'], key['allow_downgrade'], key['minimum_sequence'] > 22900)
                          for key in ours], [('release', 'active', False, True)])
        self.assertEqual(len({key['public_key_hex'] for key in keys}), len(keys))

    def test_every_key_a_player_accepts_is_for_releases_and_only_goes_forward(self):
        keys = json.loads((IMAGE.parents[1] / 'tools/update/trust.json').read_text())['keys']
        self.assertEqual([key['id'] for key in keys if key['purpose'] != 'release' or key['allow_downgrade']], [])
        self.assertGreater(len(keys), 1)

    def test_the_contents_are_a_list(self):
        root = self.root({'etc/hostname': 'y2\n', 'bin/sh': 'x' * 70})
        said = check_root.contents(root, 'public', NAMES)
        for part in ('MediaTek', 'usr/share/reborn/lastfm-api.json', 'usr/share/y2linux/report-upload.json',
                     'libfreeaptx'):
            self.assertIn(part, said.split('\n\n')[0])
        listed = [line for line in said.split('\n\n')[1].splitlines() if 'etc/y2linux/' not in line]
        self.assertEqual(listed, [
            '- 0644         70 bin/sh', '- 0644          3 etc/hostname',
            f'l 0644          0 {LINK} -> /data/firmware/mt6582'])

    def test_a_refused_root_gives_no_list(self):
        root = self.root({'usr/share/reborn/lastfm-api.json': 'MADE-UP-VALUE'})
        done = subprocess.run([sys.executable, str(IMAGE / 'helpers/check_root.py'), str(root), 'public',
                               str(IMAGE.parents[1])], capture_output=True, text=True)
        self.assertEqual((done.returncode, done.stdout), (1, ''))
        self.assertIn('usr/share/reborn/lastfm-api.json', done.stderr)
        self.assertNotIn('MADE-UP', done.stderr)

    def test_the_list_is_in_the_output(self):
        text = text_of('root-test')
        self.assertIn('check_root.py /rootfs.tar $VARIANT /project > /root-test\n', text)
        self.assertIn('echo passed >> /root-test', text)
        for name in ('helpers/check_root.py', 'helpers/key_files.py', 'helpers/templates'):
            self.assertIn(name, text)

    def test_only_named_paths_are_copied_from_the_root_stage(self):
        # For a pattern BuildKit reads the whole Buildroot tree: half a minute.
        for word, rest in stages()['root-test'][1]:
            if word == 'COPY' and '--from=rootfs' in rest:
                self.assertNotIn('*', rest)

    def test_an_unknown_variant_is_refused(self):
        with self.assertRaises(ValueError):
            self.failures('other')

    def test_the_stage_checks_the_built_root(self):
        text = text_of('root-test')
        self.assertIn('verify-ffmpeg.py --buildroot-output', text)
        self.assertIn('check_root.py /rootfs.tar $VARIANT', text)

    def test_the_stage_is_given_only_what_it_reads(self):
        # BuildKit reads every file of a mount to know whether it changed: the whole Buildroot
        # folder took it longer than all of this stage's checks.
        text = text_of('root-test')
        self.assertEqual(re.findall(r'from=rootfs,source=(\S+),target=(\S+)', text),
                         [('$OUT/buildroot/target', '/built/target'),
                          ('$OUT/buildroot/images/rootfs.tar', '/rootfs.tar')])
        self.assertIn('--from=rootfs $OUT/ffmpeg-built/ /built/', text)
        self.assertIn('cp --parents build/ffmpeg-*/config*.h $OUT/ffmpeg-built/', text_of('rootfs'))


if __name__ == '__main__':
    unittest.main()
