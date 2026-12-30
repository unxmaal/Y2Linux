"""The owner's keys are variables: rendered from templates into the root, in the packaging
container, outside BuildKit. All values here are made up."""
import contextlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

from tests.test_image_contexts import commit, git
from tools.image import build, contexts, package
from tools.image.helpers import key_files, keyroot
from tools.update import parts

HELPERS = Path(__file__).resolve().parents[1] / 'tools/image/helpers'
VALUES = {'Y2_LASTFM_API_KEY': 'deadbeef' * 4, 'Y2_LASTFM_SHARED_SECRET': 'feedc0de' * 4,
          'Y2_REPORT_UPLOAD_KEY': 'MADE-UP-upload-key-0000000000000000'}
LASTFM = 'usr/share/reborn/lastfm-api.json'
REPORT = 'usr/share/y2linux/report-upload.json'


def no_values(case, text):
    for value in VALUES.values():
        case.assertNotIn(value, text)


class Folder(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name)


class Render(unittest.TestCase):
    def test_the_files_are_what_json_dump_wrote_before(self):
        self.assertEqual(key_files.render(VALUES), {
            LASTFM: json.dumps({'api_key': VALUES['Y2_LASTFM_API_KEY'],
                                'shared_secret': VALUES['Y2_LASTFM_SHARED_SECRET']}),
            REPORT: json.dumps({'upload_key': VALUES['Y2_REPORT_UPLOAD_KEY']})})

    def test_a_missing_or_empty_variable_gives_no_file(self):
        self.assertEqual(key_files.render({}), {})
        self.assertEqual(key_files.render(dict.fromkeys(VALUES, '')), {})
        only = {'Y2_REPORT_UPLOAD_KEY': VALUES['Y2_REPORT_UPLOAD_KEY']}
        self.assertEqual(list(key_files.render(only)), [REPORT])

    def test_one_of_the_two_lastfm_values_alone_is_refused(self):
        for given, absent in (('Y2_LASTFM_API_KEY', 'Y2_LASTFM_SHARED_SECRET'),
                              ('Y2_LASTFM_SHARED_SECRET', 'Y2_LASTFM_API_KEY')):
            for empty in ({}, {absent: ''}):
                with self.subTest(given), self.assertRaises(SystemExit) as refused:
                    key_files.render({given: VALUES[given], **empty})
                self.assertIn(absent + ' is missing', str(refused.exception))
                no_values(self, str(refused.exception))

    def test_a_value_of_the_wrong_form_names_the_variable_and_never_the_value(self):
        wrong = {'Y2_LASTFM_API_KEY': ['DEADBEEF' * 4, 'deadbeef' * 3, 'deadbeef' * 4 + '\n'],
                 'Y2_LASTFM_SHARED_SECRET': ['g' * 32, '"' + 'a' * 31],
                 'Y2_REPORT_UPLOAD_KEY': ['short-made-up', 'x' * 129, 'sp ace' * 8]}
        for name, values in wrong.items():
            for value in values:
                with self.subTest(name, length=len(value)), \
                        self.assertRaises(SystemExit) as refused:
                    key_files.render({**VALUES, name: value})
                self.assertIn(name, str(refused.exception))
                self.assertNotIn(value.strip(), str(refused.exception))

    def test_the_templates_hold_names_and_no_value(self):
        found = sorted((HELPERS / 'templates').iterdir())
        self.assertEqual([path.name for path in found],
                         ['lastfm-api.json.in', 'report-upload.json.in'])
        names = []
        for path in found:
            values = json.loads(path.read_text()).values()
            for value in values:
                self.assertRegex(value, r'^\$\{Y2_\w+\}$')
                names.append(value[2:-1])
        self.assertEqual(sorted(names), sorted(VALUES))

    def test_taking_the_values_removes_them_from_the_environment(self):
        environ = {**VALUES, 'PATH': '/bin', 'Y2_LASTFM_API_KEY': VALUES['Y2_LASTFM_API_KEY']}
        self.assertEqual(key_files.take(environ), VALUES)
        self.assertEqual(environ, {'PATH': '/bin'})
        environ = {'Y2_LASTFM_API_KEY': VALUES['Y2_LASTFM_API_KEY']}
        with self.assertRaises(SystemExit):
            key_files.take(environ)
        self.assertEqual(environ, {})


class OldWay(Folder):
    """tools/production/build.py takes the same variables."""

    def test_the_owners_folder_is_no_longer_read(self):
        from tools.production import build as old
        folder = self.folder / 'home/.local/share/y2linux'
        folder.mkdir(parents=True)
        for name, text in key_files.render(VALUES).items():
            path = folder / name.rsplit('/', 1)[-1]
            path.write_text(text)
            path.chmod(0o600)
        out = self.folder / 'out'
        out.mkdir()
        with mock.patch.dict(os.environ, {'HOME': str(self.folder / 'home')}, clear=True), \
                mock.patch.object(Path, 'home', return_value=self.folder / 'home'), \
                contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(old.lastfm_key(out))
            self.assertFalse(old.report_upload_key(out))
        self.assertEqual(list(out.iterdir()), [])


def tar_of(path, entries):
    """entries: name -> (bytes or None for a folder, mode, uid)."""
    with tarfile.open(path, 'w') as archive:
        for name, (body, mode, uid) in entries.items():
            info = tarfile.TarInfo('./' + name)
            info.mode, info.uid, info.gid, info.mtime = mode, uid, uid, 9
            if body is None:
                info.type = tarfile.DIRTYPE
                archive.addfile(info)
            else:
                info.size = len(body)
                archive.addfile(info, io.BytesIO(body))


class Root(Folder):
    """helpers/keyroot.py: what may differ between the root as built and with its keys."""

    BASE = {'usr': (None, 0o755, 0), 'usr/share': (None, 0o755, 0),
            'usr/share/reborn': (None, 0o755, 0), 'usr/a': (b'a', 0o644, 0)}

    def check(self, changed=None, rendered=None):
        rendered = rendered or key_files.render(VALUES)
        after = dict(self.BASE)
        after['usr/share/y2linux'] = (None, 0o755, 0)
        for name, text in rendered.items():
            after[name] = (text.encode(), 0o600, 0)
        after.update(changed or {})
        tar_of(self.folder / 'old.tar', self.BASE)
        tar_of(self.folder / 'new.tar', {k: v for k, v in after.items() if v})
        keyroot.check(self.folder / 'old.tar', self.folder / 'new.tar', rendered)

    def test_the_two_files_and_a_folder_for_them_pass(self):
        self.check()

    def test_a_wrong_mode_owner_content_or_any_other_change_fails(self):
        text = key_files.render(VALUES)[LASTFM].encode()
        for what, changed in (
                ('mode', {LASTFM: (text, 0o644, 0)}), ('owner', {LASTFM: (text, 0o600, 1000)}),
                ('content', {LASTFM: (b'{}', 0o600, 0)}), ('missing', {LASTFM: None}),
                ('other changed', {'usr/a': (b'b', 0o644, 0)}), ('other gone', {'usr/a': None}),
                ('other added', {'usr/b': (b'b', 0o644, 0)}),
                ('folder mode', {'usr/share/y2linux': (None, 0o700, 0)})):
            with self.subTest(what), self.assertRaises(SystemExit) as refused:
                self.check(changed)
            no_values(self, str(refused.exception))

    def test_versions_json_changes_only_to_what_it_should_say(self):
        base = {**self.BASE, 'etc/y2linux/versions.json': (b'{}', 0o644, 0)}
        tar_of(self.folder / 'old.tar', base)
        for body, mode, right in ((b'{"carries": ["lastfm"]}', 0o644, True), (b'{"carries": []}', 0o644, False),
                                  (b'{"carries": ["lastfm"]}', 0o600, False)):
            tar_of(self.folder / 'new.tar', {**base, LASTFM: (b'x', 0o600, 0),
                                             'etc/y2linux/versions.json': (body, mode, 0)})
            with contextlib.nullcontext() if right else self.assertRaisesRegex(SystemExit, 'changed: etc/y2linux'):
                keyroot.check(self.folder / 'old.tar', self.folder / 'new.tar', {LASTFM: 'x'}, '{"carries": ["lastfm"]}')

    def test_a_root_that_already_holds_a_key_file_is_refused(self):
        tar_of(self.folder / 'old.tar', {**self.BASE, LASTFM: (b'{}', 0o600, 0)})
        tar_of(self.folder / 'new.tar', {**self.BASE, LASTFM: (b'{}', 0o600, 0)})
        with self.assertRaisesRegex(SystemExit, 'already'):
            keyroot.check(self.folder / 'old.tar', self.folder / 'new.tar', {LASTFM: '{}'})

    def test_the_files_are_written_for_their_owner_only(self):
        (self.folder / 'usr/share').mkdir(parents=True)
        keyroot.add(self.folder, key_files.render(VALUES))
        for name, text in key_files.render(VALUES).items():
            path = self.folder / name
            self.assertEqual(path.read_text(), text)
            self.assertEqual(path.stat().st_mode & 0o7777, 0o600)
            self.assertEqual(path.parent.stat().st_mode & 0o7777, 0o755)

    UUID = '79324c69-6e75-4801-8000-000000000101'
    CONFIG = ('BR2_TARGET_ROOTFS_EXT2_SIZE="512M"\nBR2_TARGET_ROOTFS_EXT2_LABEL="Y2ROOT"\n'
              'BR2_TARGET_ROOTFS_EXT2_INODES=0\nBR2_TARGET_ROOTFS_EXT2_RESBLKS=5\n'
              'BR2_TARGET_ROOTFS_EXT2_INODE_SIZE=256\nBR2_TARGET_ROOTFS_EXT2_GEN="4"\n'
              'BR2_TARGET_ROOTFS_EXT2_MKFS_OPTIONS="-O ^64bit -U u -E a=0,hash_seed=u"\n'
              'BR2_TARGET_ROOTFS_TAR_OPTIONS=""\n')

    def test_mkfs_is_called_with_buildroots_settings(self):
        self.assertEqual(keyroot.mkfs(self.CONFIG, 'tree', 'out'),
                         ['mkfs.ext4', '-d', 'tree', '-N', '0', '-m', '5', '-L', 'Y2ROOT',
                          '-I', '256', '-O', '^64bit', '-U', 'u', '-E', 'a=0,hash_seed=u',
                          'out', '512M'])

    def test_a_setting_the_remake_does_not_know_is_refused(self):
        with self.assertRaisesRegex(SystemExit, 'INODE_SIZE'):
            keyroot.mkfs(self.CONFIG.replace('BR2_TARGET_ROOTFS_EXT2_INODE_SIZE=256\n', ''),
                         'tree', 'out')
        with self.assertRaisesRegex(SystemExit, 'TAR_OPTIONS'):
            keyroot.mkfs(self.CONFIG.replace('TAR_OPTIONS=""', 'TAR_OPTIONS="-x"'), 'tree', 'out')

    @unittest.skipUnless(shutil.which('mkfs.ext4') and shutil.which('debugfs') and os.geteuid() == 0,
                         'needs e2fsprogs and root')
    def test_a_remade_root_names_its_new_key_everywhere(self):
        build_folder, tree = self.folder / 'out/name', self.folder / 'plain'
        images, host = build_folder / 'buildroot/images', build_folder / 'buildroot/host/bin'
        for name in (images, host, self.folder / 'buildroot', self.folder / 'tools/update',
                     tree / 'usr/share/reborn', tree / 'etc/y2linux'):
            name.mkdir(parents=True)
        shutil.copy(HELPERS.parents[1] / 'update/parts.py', self.folder / 'tools/update')
        (self.folder / 'buildroot/inputs.lock.json').write_text('{"source_date_epoch": 9}')
        (host / 'fakeroot').write_text('#!/bin/sh\nshift\nexec "$@"\n')
        (host / 'fakeroot').chmod(0o755)
        config = (self.CONFIG.replace('512M', '16M').replace('-U u', f'-U {self.UUID}')
                  .replace('hash_seed=u', f'hash_seed={self.UUID}').replace('a=0', 'lazy_itable_init=0'))
        (build_folder / 'buildroot/.config').write_text(config)
        for path in (build_folder / 'versions.json', tree / 'etc/y2linux/versions.json'):
            path.write_text('{"edition": "private", "carries": []}')
        env = dict(os.environ, SOURCE_DATE_EPOCH='9', E2FSPROGS_FAKE_TIME='9')
        subprocess.run(f'find {tree} -print0 | xargs -0 touch -hd @9', shell=True, check=True)
        subprocess.run(['sh', '-c', keyroot.TAR, 'sh', tree, images / 'rootfs.tar'], check=True, env=env)
        subprocess.run(keyroot.mkfs(config, tree, images / 'rootfs.ext2'), check=True, env=env,
                       stdout=subprocess.DEVNULL)
        with contextlib.redirect_stdout(io.StringIO()):
            keyroot.remake(build_folder, VALUES)
        said = (build_folder / 'versions.json').read_text()
        self.assertEqual(json.loads(said), {'edition': 'private', 'carries': ['lastfm', 'reports']})
        inside = [read() for name, read in parts.ext4(images / 'rootfs.ext2') if name == parts.VERSIONS]
        self.assertEqual(inside, [said.encode()])
        self.assertEqual(parts.carried(parts.search(parts.ext4(images / 'rootfs.ext2'))), ['lastfm', 'reports'])

    def test_without_values_the_images_are_left_alone(self):
        with contextlib.redirect_stdout(io.StringIO()) as said, \
                mock.patch.object(keyroot.subprocess, 'run') as run:
            keyroot.remake(self.folder / 'no-build', {})
        run.assert_not_called()
        self.assertIn('no Last.fm', said.getvalue())
        self.assertIn('never uploads', said.getvalue())


class Stdin(Folder):
    """How the values reach the container and the programs in it: stdin and nothing else."""

    def test_the_values_are_one_json_object(self):
        for data, found in ((json.dumps(VALUES), VALUES), ('', {}), ('{}', {}), ('\n', {})):
            self.assertEqual(keyroot.read_values(io.StringIO(data)), found)
        self.assertEqual(keyroot.read_values(None), {})

    def test_anything_else_is_refused_without_repeating_it(self):
        text = json.dumps(VALUES)
        for data in (text[:-2], '["%s"]' % VALUES['Y2_REPORT_UPLOAD_KEY'],
                     json.dumps({'PATH': VALUES['Y2_REPORT_UPLOAD_KEY']}),
                     json.dumps({'Y2_REPORT_UPLOAD_KEY': [VALUES['Y2_REPORT_UPLOAD_KEY']]})):
            with self.subTest(length=len(data)), self.assertRaises(SystemExit) as refused:
                keyroot.read_values(io.StringIO(data))
            no_values(self, str(refused.exception))
            self.assertIsNone(refused.exception.__cause__)
            self.assertTrue(refused.exception.__suppress_context__
                            or refused.exception.__context__ is None)

    def test_the_session_under_fakeroot_gets_them_on_stdin_too(self):
        build_folder = self.folder / 'out/name'
        (self.folder / 'buildroot').mkdir()
        (self.folder / 'buildroot/inputs.lock.json').write_text('{"source_date_epoch": 9}')
        (build_folder / 'buildroot').mkdir(parents=True)
        with contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(keyroot.subprocess, 'run', side_effect=KeyError) as run, \
                self.assertRaises(KeyError):
            keyroot.remake(build_folder, VALUES)
        args, kwargs = run.call_args
        self.assertEqual(json.loads(kwargs['input']), VALUES)
        self.assertFalse(set(VALUES) & set(kwargs['env']))
        no_values(self, ' '.join(args[0]) + ' '.join(kwargs['env'].values()))

    def test_without_keys_stdin_may_be_empty_or_closed(self):
        script = str(HELPERS / 'keyroot.py')
        for how in ({'input': b''}, {'stdin': subprocess.DEVNULL}):
            done = subprocess.run([sys.executable, script, '/no/build'], capture_output=True,
                                  **how)
            self.assertEqual(done.returncode, 0, done.stderr)
        done = subprocess.run(['sh', '-c', 'exec "$@" <&-', 'sh', sys.executable, script,
                               '/no/build'], capture_output=True)
        self.assertEqual(done.returncode, 0, done.stderr)


class Container(unittest.TestCase):
    def test_the_container_is_given_stdin_and_no_variable_and_keeps_no_log(self):
        with tempfile.TemporaryDirectory() as folder:
            line = package.command('img', folder, folder, Path(folder) / 'e', None, True,
                                   name='y2-package-x')
        self.assertEqual(line[line.index('--name') + 1], 'y2-package-x')
        self.assertIn('--rm', line)
        self.assertIn('--interactive', line[:line.index('img')])
        self.assertEqual(line[line.index('--log-driver') + 1], 'none')
        for option in ('--env', '-e', '--env-file', '--label'):
            self.assertNotIn(option, line)

    def test_a_stop_reaches_the_program_in_the_container(self):
        # Docker passes the signal to process 1, and a shell as process 1 ignores it.
        with tempfile.TemporaryDirectory() as folder:
            line = package.command('img', folder, folder, Path(folder) / 'e', None, True)
        self.assertIn('--init', line[:line.index('img')])

    def test_packaging_reads_stdin_once_before_it_reads_the_root(self):
        script = (HELPERS / 'package.sh').read_text()
        remade = script.index('keyroot.py')
        closed = script.index('exec </dev/null')
        self.assertLess(remade, closed)
        self.assertLess(closed, script.index('tools/production/package.py --build'))
        self.assertNotIn('set -x', script)
        for name in VALUES:
            self.assertNotIn(name, script)


class Watch(unittest.TestCase):
    def test_the_data_goes_to_stdin_which_is_then_closed(self):
        with tempfile.TemporaryDirectory() as folder:
            got = Path(folder) / 'got'
            build.watch([sys.executable, '-c',
                         'import sys; open(sys.argv[1], "w").write(sys.stdin.read())', str(got)],
                        Path('/'), 0, data=b'made up')
            self.assertEqual(got.read_text(), 'made up')

    def test_a_program_that_dies_early_neither_hangs_nor_shows_the_data(self):
        data = json.dumps(VALUES).encode() * 20000      # far more than a pipe holds
        for code in ('import sys; sys.exit(3)', 'import os, time; os.close(0); os._exit(3)'):
            with self.assertRaises(SystemExit) as ended:
                build.watch([sys.executable, '-c', code], Path('/'), 0, data=data)
            self.assertEqual(ended.exception.code, 3)
            self.assertIsNone(ended.exception.__context__)

    def test_an_interrupted_watch_takes_its_process_with_it(self):
        process = mock.Mock()
        process.poll.return_value = None
        with mock.patch.object(build.subprocess, 'Popen', return_value=process), \
                mock.patch.object(build.time, 'sleep', side_effect=KeyboardInterrupt), \
                self.assertRaises(KeyboardInterrupt):
            build.watch(['docker'], Path('/'), 0)
        process.terminate.assert_called_once()
        process.wait.assert_called()


@unittest.skipUnless(shutil.which('git'), 'needs git')
class Main(Folder):
    """build.py with variables: docker is recorded, never run."""

    def setUp(self):
        super().setUp()
        self.repo = self.folder / 'repo'
        commit(self.repo, {
            'tools/build/inputs.lock.json': json.dumps({
                'source_date_epoch': 7, 'build_user': 'u', 'build_host': 'h',
                'base_archives': [{'name': 'linux-6.1.tar.xz', 'sha256': 'ab' * 32}]}),
            'buildroot/inputs.lock.json': json.dumps({'version': '1', 'source_date_epoch': 9}),
            'tools/production/release.json': json.dumps({'rootfs_version': 'x.7'}),
            'tools/image/Dockerfile': 'x\n', 'platform/a': 'a\n'})
        git(self.repo, 'tag', '-a', 'v1', '-m', 'v1')
        git(self.repo, 'remote', 'add', 'origin', 'https://github.com/someone/Y2')
        self.stock = self.folder / 'stock'
        self.stock.mkdir()
        self.export = self.folder / 'package'
        self.lines, self.environments, self.quiet, self.fails = [], [], [], None
        self.inputs = []

    def watch(self, line, disk, floor, data=None, named=False):
        self.lines.append(line)
        self.environments.append(dict(os.environ))
        self.inputs.append(data)
        if 'run' in line[:4]:
            (self.export / 'install').mkdir()
            (self.export / 'install/Y2ROOT.img').write_text(VALUES['Y2_REPORT_UPLOAD_KEY'])
            (self.export / 'make-data.sh').write_text('x')
            if self.fails:
                self.fails()

    def main(self, environ, *more):
        said = io.StringIO()
        patches = (mock.patch.object(build, 'HERE', self.repo),
                   mock.patch.object(build, 'watch', self.watch),
                   mock.patch.object(build, 'quiet', self.quiet.append),
                   mock.patch.object(build, 'host_folders', lambda *_: dict.fromkeys(
                       ('downloads', 'dl', 'env', 'rust'), self.folder / 'stock')),
                   mock.patch.object(contexts, 'export', lambda *a, **k: None),
                   mock.patch.object(build.archives, 'check'),
                   mock.patch.dict(os.environ, environ))
        for patch in patches:
            patch.start()
        try:
            with contextlib.redirect_stdout(said):
                build.main(['--linux', str(self.repo), '--reborn', str(self.repo), '--contexts',
                            str(self.folder / 'ctx'), '--out', str(self.folder / 'out'),
                            '--min-free-gb', '0', *more])
        finally:
            for patch in reversed(patches):
                patch.stop()
            no_values(self, said.getvalue() + ' '.join(sum(self.lines + self.quiet, [])))
        return said.getvalue()

    def packaged(self, environ):
        owner = self.folder / 'owner.pub'
        owner.write_text('ssh-ed25519 AAAA made-up\n')
        run = subprocess.run
        with mock.patch.object(subprocess, 'run', lambda line, *a, **k:
                               None if line[0] == 'ssh-keygen' else run(line, *a, **k)):
            return self.main(environ, '--package', str(self.export), '--stock', str(self.stock),
                             '--public-key', str(owner))

    def test_a_public_package_with_a_key_starts_nothing(self):
        for name in VALUES:
            given = VALUES if 'LASTFM' in name else {name: VALUES[name]}
            with self.subTest(name), self.assertRaisesRegex(SystemExit, name) as refused:
                self.main(given, '--package', str(self.export), '--stock', str(self.stock), '--public')
            no_values(self, str(refused.exception))
        self.assertEqual(self.lines, [])
        self.main({}, '--package', str(self.export), '--stock', str(self.stock), '--public')
        self.assertEqual(json.loads(self.inputs[self.run_line()]), {})

    def run_line(self):
        found = [i for i, line in enumerate(self.lines) if line[3] == 'run']
        self.assertEqual(len(found), 1)
        return found[0]

    def removed(self):
        line = self.lines[self.run_line()]
        name = line[line.index('--name') + 1]
        self.assertIn(['docker', '--context', 'rootless', 'rm', '--force', name], self.quiet)

    def test_only_the_packaging_containers_stdin_gets_the_values(self):
        self.packaged(VALUES)
        at = self.run_line()
        for i, (line, environ, data) in enumerate(zip(self.lines, self.environments,
                                                      self.inputs)):
            self.assertFalse(set(VALUES) & set(environ), line)
            no_values(self, ' '.join(environ.values()))
            self.assertNotIn('--secret', line)
            given = [line[k + 1] for k, part in enumerate(line) if part == '--env']
            self.assertEqual(given, [f'Y2_{name}_PAGE=https://github.com/someone/Y2'
                                     for name in ('LINUX', 'REBORN')] if i == at else [])
            if i == at:
                self.assertEqual(json.loads(data), VALUES)
            else:
                self.assertIsNone(data)
        self.removed()
        self.assertTrue((self.export / 'install/Y2ROOT.img').exists())

    def test_the_build_says_what_the_image_will_not_have(self):
        said = self.packaged(dict.fromkeys(VALUES, ''))
        self.assertIn('no Last.fm', said)
        self.assertIn('never uploads', said)
        self.assertEqual(json.loads(self.inputs[self.run_line()]), {})

    def test_keys_without_a_package_go_nowhere_and_the_build_says_so(self):
        said = self.main(VALUES)
        self.assertIn('--package', said)

    def test_a_wrong_value_starts_nothing(self):
        with self.assertRaisesRegex(SystemExit, 'Y2_LASTFM_API_KEY'):
            self.packaged({**VALUES, 'Y2_LASTFM_API_KEY': 'nope'})
        self.assertEqual(self.lines, [])

    def left(self):
        return sorted(path.name for path in self.export.iterdir())

    def test_a_failed_run_leaves_nothing_and_no_container(self):
        def fail():
            raise SystemExit(1)
        self.fails = fail
        with self.assertRaises(SystemExit):
            self.packaged(VALUES)
        self.assertEqual(self.left(), [])
        self.removed()

    def test_an_interrupted_run_leaves_nothing_and_no_container(self):
        for stop in (lambda: signal.raise_signal(signal.SIGINT),
                     lambda: signal.raise_signal(signal.SIGTERM),
                     lambda: signal.raise_signal(signal.SIGHUP)):
            before = {s: signal.getsignal(s) for s in (signal.SIGTERM, signal.SIGHUP)}
            self.lines, self.inputs, self.quiet, self.fails = [], [], [], stop
            with self.assertRaises((KeyboardInterrupt, SystemExit)):
                self.packaged(VALUES)
            self.assertEqual(self.left(), [])
            self.removed()
            self.assertEqual({s: signal.getsignal(s) for s in before}, before)

    def test_the_old_options_are_gone(self):
        for option in ('--lastfm-key', '--report-key', '--keys-label'):
            with self.subTest(option), contextlib.redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit):
                build.parser().parse_args([option, 'x'])
