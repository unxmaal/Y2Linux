"""The locked environment's files are compared with a fresh unpack of the locked archives."""
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import tarfile
import tempfile
import unittest

from tests.test_image_contexts import commit
from tests.test_image_dockerfile import stages, text_of
from tools.image import contexts
from tools.image.helpers import env


def tree(root, files):
    for name, text in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text)


class Differences(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.env, self.fresh = self.root / 'env', self.root / 'fresh'
        for folder in (self.env, self.fresh):
            tree(folder, {'bin/sh': 'sh\n', 'etc/os': 'os\n', 'var/log/apk.log': folder.name})
            (folder / 'bin/link').symlink_to('sh')
        (self.env / '.y2-build-lock').write_text('x\n')

    def names(self):
        return [line.split(':')[0] for line in env.differences(self.env, self.fresh)]

    def test_the_marker_and_apks_log_are_not_compared(self):
        self.assertEqual(self.names(), [])

    def test_a_folders_group_write_bit_is_the_hosts_umask(self):
        (self.env / 'etc').chmod(0o775)
        (self.fresh / 'etc').chmod(0o755)
        self.assertEqual(self.names(), [])

    def test_one_changed_byte_is_named(self):
        (self.env / 'etc/os').write_text('oz\n')
        self.assertEqual(self.names(), ['etc/os'])

    def test_a_missing_and_an_added_file_are_named(self):
        (self.env / 'etc/os').unlink()
        (self.env / 'etc/more').write_text('x')
        self.assertEqual(self.names(), ['etc/more', 'etc/os'])

    def test_a_files_mode_and_a_links_target_are_compared(self):
        (self.env / 'bin/sh').chmod(0o755)
        (self.fresh / 'bin/sh').chmod(0o775)
        (self.env / 'bin/link').unlink()
        (self.env / 'bin/link').symlink_to('other')
        self.assertEqual(self.names(), ['bin/link', 'bin/sh'])

    def test_a_link_to_a_folder_is_not_followed(self):
        (self.env / 'sbin').symlink_to('bin')
        (self.fresh / 'sbin').mkdir()
        self.assertEqual(self.names(), ['sbin'])

    def test_a_difference_stops_the_step_without_a_stamp(self):
        stamp = self.root / 'stamp'
        (self.env / 'etc/os').write_text('oz\n')
        said = io.StringIO()
        with contextlib.redirect_stdout(said), self.assertRaisesRegex(SystemExit, 'differ'):
            env.compare(self.env, self.fresh, stamp)
        self.assertIn('etc/os', said.getvalue())
        self.assertFalse(stamp.exists())

    def test_equal_folders_give_the_stamp(self):
        env.compare(self.env, self.fresh, self.root / 'stamp')
        self.assertRegex((self.root / 'stamp').read_text(), r'^\d+ entries')


class Unpack(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for name in ('locks', 'downloads', 'apks'):
            (self.root / name).mkdir()
        tree(self.root / 'mini', {'bin/busybox': 'b\n'})
        (self.root / 'mini/bin/sh').symlink_to('/bin/busybox')
        with tarfile.open(self.root / 'downloads/alpine.tar.gz', 'w:gz') as out:
            out.add(self.root / 'mini', arcname='.')
        for name in ('a.apk', 'b.apk'):
            (self.root / 'apks' / name).write_text(name)

    def entry(self, folder, name):
        digest = hashlib.sha256((self.root / folder / name).read_bytes()).hexdigest()
        return {'name': name, 'sha256': digest}

    def unpack(self, **changed):
        base = {'base_archives': [{**self.entry('downloads', 'alpine.tar.gz'),
                                   'destination': 'rootfs'}],
                'apk_packages': [self.entry('apks', 'a.apk')], **changed}
        (self.root / 'locks/inputs.lock.json').write_text(json.dumps(base))
        (self.root / 'locks/connectivity-host.lock.json').write_text(
            json.dumps({'apk_packages': [self.entry('apks', 'b.apk')]}))
        env.unpack(*(self.root / name for name in
                     ('locks', 'downloads', 'apks', 'rootfs', 'packages')))

    def test_the_base_is_unpacked_and_the_packages_are_set_apart(self):
        self.unpack()
        self.assertEqual(os.readlink(self.root / 'rootfs/bin/sh'), 'busybox')
        # packages: prepare.py's mount of the archives leaves the folder behind.
        for name in ('project', 'src', 'build', 'packages'):
            self.assertTrue((self.root / 'rootfs' / name).is_dir(), name)
        self.assertEqual(os.listdir(self.root / 'packages/base'), ['a.apk'])
        self.assertEqual(os.listdir(self.root / 'packages/extra'), ['b.apk'])

    def test_an_archive_with_another_hash_is_refused(self):
        for changed in ('downloads/alpine.tar.gz', 'apks/a.apk'):
            with self.subTest(changed):
                entry = self.entry(*changed.split('/'))
                entry['sha256'] = '0' * 64
                key = 'base_archives' if changed.startswith('downloads') else 'apk_packages'
                with self.assertRaisesRegex(SystemExit, 'sha256'):
                    self.unpack(**{key: [{**entry, 'destination': 'rootfs'}]})


class Stages(unittest.TestCase):
    def test_the_packages_are_added_in_the_locked_base_without_network(self):
        self.assertEqual(stages()['env-base'][0], 'scratch')
        runs = [rest for word, rest in stages()['env-base'][1] if word == 'RUN']
        self.assertEqual(len(runs), 1)
        self.assertIn('--network=none', runs[0])
        self.assertEqual(runs[0].count('apk add --no-network'), 2)
        self.assertLess(runs[0].index('/packages/base/'), runs[0].index('/packages/extra/'))

    def test_what_differs_from_one_preparation_to_the_next_is_in_no_key(self):
        """prepare.py's log holds the time and its folders the umask. A stage's key is what it copies,
        so the first copy drops them and the second is taken by its content."""
        copy = [rest.split() for word, rest in stages()['env-copy'][1] if word == 'COPY']
        self.assertEqual(copy, [['--from=env', '--chmod=go-w',
                                 *(f'--exclude={name}' for name in env.IGNORED), '/', '/']])
        self.assertEqual(stages()['locked-env'][0], 'scratch')
        self.assertEqual([rest for word, rest in stages()['locked-env'][1] if word == 'COPY'],
                         ['--from=env-copy / /'])

    def test_only_the_comparison_and_the_first_copy_see_the_folder(self):
        whole = {name for name, (_, words) in stages().items() for word, rest in words
                 if '--from=env ' in rest or re.search(r'from=env,(?!source=)', rest)}
        self.assertEqual(whole, {'env-copy', 'env-check'})

    def test_the_env_context_the_build_uses_is_the_one_compared(self):
        self.assertIn('--from=env ', text_of('env-copy'))
        check = text_of('env-check')
        self.assertIn('from=env,target=/env', check)
        self.assertIn('from=env-base,target=/fresh', check)
        self.assertIn('env.py compare /env /fresh /env-checked', check)

    def test_the_output_waits_for_the_comparison(self):
        self.assertIn('--from=env-check /env-checked /checks/environment', text_of('output'))

    def test_the_stages_inputs_are_listed(self):
        for name in ('prepare.py', 'inputs.lock.json', 'connectivity-host.lock.json'):
            self.assertTrue(contexts.listed('tools/build/' + name), name)


@unittest.skipUnless(shutil.which('git'), 'needs git')
class HostFolders(unittest.TestCase):
    def test_the_build_gets_the_folder_of_the_locked_packages(self):
        from unittest import mock
        from tools.image import build
        with tempfile.TemporaryDirectory() as folder:
            repo, cache = Path(folder) / 'repo', Path(folder) / 'cache'
            head = commit(repo, {
                'tools/build/inputs.lock.json': '{}',
                'tools/build/connectivity-host.lock.json': '{}',
                'tools/build/rust-toolchain.lock.json': '{"version": "1", "packages": []}',
                'rust-toolchain.toml': '[toolchain]\nchannel="1"\n'})
            fingerprint = hashlib.sha256(b'{}{}').hexdigest()
            marked = cache / ('environment-m5-' + fingerprint[:12])
            marked.mkdir(parents=True)
            (marked / '.y2-build-lock').write_text(fingerprint + '\n')
            with mock.patch.object(build.rust, 'fetch'):
                found = build.host_folders(repo, head, repo, head, cache, cache)
            self.assertEqual(found['apks'], cache / 'apks')
