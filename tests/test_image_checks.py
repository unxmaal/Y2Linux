"""The checks inside the image build: their stages, their stamps and the root's own check."""
import io
from pathlib import Path
import re
import tarfile
import tempfile
import unittest

from tests.test_image_dockerfile import IMAGE, stages, text_of
from tools.image.helpers import check_root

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


class Stamps(unittest.TestCase):
    def test_output_and_package_copy_every_stamp(self):
        for target in ('output', 'package'):
            for stage, (path, name) in STAMPS.items():
                with self.subTest(target=target, stage=stage):
                    self.assertRegex(text_of(target), re.escape(
                        f'--from={stage} {path} /checks/{name}') + r'(\n|$)')

    def test_every_check_stage_is_one_of_them(self):
        found = {name for name in stages() if name.endswith(('-check', '-test'))}
        self.assertEqual(found, set(STAMPS))

    def test_the_package_takes_no_stamp(self):
        self.assertNotIn('/checks', (IMAGE / 'helpers/package.sh').read_text())

    def test_every_check_runs_again_when_asked(self):
        for stage in STAMPS:
            with self.subTest(stage):
                self.assertTrue(declares_test_run_before_its_run(stage))


class KernelAndQuality(unittest.TestCase):
    def test_the_kernel_configuration_is_checked_as_the_build_left_it(self):
        text = text_of('kernel-check')
        self.assertIn('--from=kernel-out /.config', text)
        self.assertIn('check_config.py /in/.config', text)

    def test_the_quality_limits_see_both_trees(self):
        text = text_of('quality-test')
        for part in ('platform/crates', '--from=reborn app $REBORN/app/',
                     '--from=reborn crates $REBORN/crates/', 'code-quality-baseline.json',
                     'python3 $PROJECT/tools/development/code-quality.py'):
            self.assertIn(part, text)


class Platform(unittest.TestCase):
    def test_format_lint_tests_and_recorded_cases(self):
        text = text_of('platform-test')
        for part in ('cargo fmt --all --check', '-- -D warnings', 'cargo test --offline --locked',
                     'Y2_PLATFORM_RUST=', 'umask 022', 'type=tmpfs,target=/tmp,size=1g',
                     'type=tmpfs,target=$PROJECT/platform/target', 'from=rust,'):
            self.assertIn(part, text)
        for module in ('differential', 'argparse', 'devices', 'observation', 'power_rpc',
                       'reports', 'suspend'):
            self.assertIn(f'tests.test_platform_{module}', text)

    def test_at_most_six_jobs(self):
        text = text_of('platform-test')
        self.assertEqual(set(re.findall(r'-j(\d+)', text)), {'6'})
        self.assertIn('RUST_TEST_THREADS=6', text)
        self.assertIn('taskset -c 0-5 python3 -m unittest', text)


# mogrix's as_root() tests, which hang in a build step.
USER_RANGE = [
    'app_runs_as_user_990_and_nothing_more', 'limits_apply_as_user_990',
    'app_as_user_990_dies_with_the_thread_that_started_it', 'a_full_disk_does_not_stop_the_app',
    'install_as_root_gives_state_to_user_990', 'state_folder_belongs_to_user_990_when_root']


class Reborn(unittest.TestCase):
    def test_format_lint_tests_and_the_share_page(self):
        text = text_of('reborn-test')
        for part in ('cargo fmt --all --check', '-- -D warnings', 'cargo test --offline --locked',
                     'share/tests/page.test.mjs', 'umask 022', 'from=rust,',
                     'type=tmpfs,target=$REBORN/target', '--from=ffmpeg-host /ffmpeg'):
            self.assertIn(part, text)
        self.assertEqual(set(re.findall(r'-j(\d+)', text)), {'6'})

    def test_only_the_tests_that_need_a_user_range_are_left_out(self):
        # A step has no newuidmap and no subuid range: unshare --map-auto never returns there.
        self.assertEqual(re.findall(r'--skip (\w+)', text_of('reborn-test')), USER_RANGE)

    def test_ffmpeg_is_the_locked_archive(self):
        text = text_of('ffmpeg-host')
        self.assertIn('ARCHIVE_SHA256', text)
        self.assertIn('sha256sum -c', text)


NAMES = {'WIFI.defaults'}
LINK = 'lib/firmware/mediatek/mt6582'
APTX = 'usr/lib/libfreeaptx.so.0.2.2'


class Root(unittest.TestCase):
    def failures(self, variant, files=(), link='/data/firmware/mt6582'):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'rootfs.tar'
            with tarfile.open(path, 'w') as tar:
                for name in files:
                    tar.addfile(tarfile.TarInfo('./' + name), io.BytesIO())
                if link:
                    entry = tarfile.TarInfo('./' + LINK)
                    entry.type, entry.linkname = tarfile.SYMTYPE, link
                    tar.addfile(entry)
            return check_root.failures(path, variant, NAMES)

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

    def test_an_unknown_variant_is_refused(self):
        with self.assertRaises(ValueError):
            self.failures('other')

    def test_the_stage_checks_the_built_root(self):
        text = text_of('root-test')
        self.assertIn('from=rootfs,source=$OUT/buildroot', text)
        self.assertIn('verify-ffmpeg.py --buildroot-output', text)
        self.assertIn('check_root.py /built/images/rootfs.tar $VARIANT', text)


if __name__ == '__main__':
    unittest.main()
