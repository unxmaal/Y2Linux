"""The checks inside the image build: their stages, their stamps and the root's own check."""
import re
import unittest

from tests.test_image_dockerfile import IMAGE, stages, text_of

# Every stage that checks and the stamp it leaves; output and package keep them under these names.
STAMPS = {
    'env-check': ('/env-checked', 'environment'),
    'observer-test': ('/observer-selftest', 'observer-selftest'),
    'kernel-check': ('/kernel-check', 'kernel-config'),
    'quality-test': ('/quality-test', 'quality'),
    'platform-test': ('/stamp/platform-test', 'platform'),
    'reborn-test': ('/stamp/reborn-test', 'reborn'),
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


class Reborn(unittest.TestCase):
    def test_format_lint_tests_and_the_share_page(self):
        text = text_of('reborn-test')
        for part in ('cargo fmt --all --check', '-- -D warnings', 'cargo test --offline --locked',
                     'share/tests/page.test.mjs', 'umask 022', 'from=rust,',
                     'type=tmpfs,target=$REBORN/target', '--from=ffmpeg-host /ffmpeg'):
            self.assertIn(part, text)
        self.assertEqual(set(re.findall(r'-j(\d+)', text)), {'6'})

    def test_ffmpeg_is_the_locked_archive(self):
        text = text_of('ffmpeg-host')
        self.assertIn('ARCHIVE_SHA256', text)
        self.assertIn('sha256sum -c', text)


if __name__ == '__main__':
    unittest.main()
