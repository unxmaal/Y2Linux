"""y2-app-run on this machine: what an app may do once it runs, tried by a program that tries it.

In a user namespace, so it is root there and nothing here; skipped where the machine has none."""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SOURCE = REPO / 'buildroot/package/y2-session/y2-app-run.c'
# Prints {name: errno or 0}. ioctl requests are tried on a pipe: allowed ones fail with ENOTTY, not EPERM.
TRY = r'''
import ctypes, errno, fcntl, json, os, resource, socket, sys
libc = ctypes.CDLL(None, use_errno=True)
out = {}
def attempt(name, work):
    try:
        work(); out[name] = 0
    except OSError as error:
        out[name] = error.errno
def call(*arguments):
    if libc.syscall(*arguments) < 0:
        raise OSError(ctypes.get_errno(), 'syscall')
pipe = os.pipe()[0]
for name, request in json.loads(sys.argv[1]).items():
    attempt(name, lambda: fcntl.ioctl(pipe, request, 0))
for name in ('AF_UNIX', 'AF_INET', 'AF_INET6', 'AF_NETLINK', 'AF_PACKET', 'AF_ALG', 'AF_BLUETOOTH'):
    kind = socket.SOCK_RAW if name in ('AF_PACKET', 'AF_NETLINK') else socket.SOCK_STREAM
    if name == 'AF_ALG': kind = socket.SOCK_SEQPACKET
    attempt(name, lambda: socket.socket(getattr(socket, name), kind, 0).close())
attempt('ptrace', lambda: call(101, 0, 0, 0, 0))
attempt('unshare', lambda: call(272, 0x10000000))
attempt('mount', lambda: call(165, b'x', b'/tmp', b'tmpfs', 0, 0))
attempt('perf', lambda: call(298, 0, 0, -1, -1, 0))
attempt('setuid', lambda: os.setuid(0))
attempt('secret', lambda: open(sys.argv[2]).close())
attempt('program', lambda: open(sys.argv[0], 'a').close())
out['open'] = [os.readlink(f'/proc/self/fd/{fd}') for fd in os.listdir('/proc/self/fd') if os.path.exists(f'/proc/self/fd/{fd}')]
status = dict(line.split(':\t', 1) for line in open('/proc/self/status').read().splitlines() if ':\t' in line)
out['uid'], out['gid'], out['groups'] = os.getresuid(), os.getresgid(), sorted(os.getgroups())
out['status'] = {k: status[k].strip() for k in ('CapEff', 'CapPrm', 'CapBnd', 'NoNewPrivs', 'Seccomp')}
out['oom'] = open('/proc/self/oom_score_adj').read().strip()
out['processes'] = resource.getrlimit(resource.RLIMIT_NPROC)[0]
print(json.dumps(out))
'''
IOCTLS = {'grab': 0x40044590, 'revoke': 0x40044591, 'set_keycode': 0x40284504, 'set_repeat': 0x40084503,
          'set_abs': 0x401845C0, 'ctl_write': 0xC4C85513, 'ctl_write_arm': 0xC2C45513, 'ctl_lock': 0x40405514,
          'ctl_remove': 0xC0405519, 'tlv_write': 0xC008551B, 'tiocsti': 0x5412,
          'key_state': 0x80604518, 'key_bits': 0x80604521, 'abs_state': 0x80184540, 'effect': 0x40304580,
          'ctl_read': 0xC4C85512, 'pcm': 0x4142, 'drm_flip': 0xC01864B0}
FREE = ('key_state', 'key_bits', 'abs_state', 'effect', 'ctl_read', 'pcm', 'drm_flip')
EPERM, EACCES, ENOTTY = 1, 13, 25


@unittest.skipUnless(os.uname().machine == 'x86_64' and shutil.which('newuidmap') and shutil.which('gcc'),
                     'needs x86_64, gcc and a user namespace')
class AppRun(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = tempfile.TemporaryDirectory()
        folder = Path(cls.work.name)
        folder.chmod(0o755)
        cls.starter = folder / 'run'
        subprocess.run(['gcc', '-std=gnu11', '-Wall', '-Wextra', '-Werror', SOURCE, '-o', cls.starter], check=True)
        (folder / 'try.py').write_text(TRY)
        (folder / 'secret').write_text('root only')
        (folder / 'secret').chmod(0o600)
        probe = subprocess.run([*cls.space(), 'true'], capture_output=True)
        if probe.returncode:
            raise unittest.SkipTest('no user namespaces here')

    @classmethod
    def tearDownClass(cls):
        cls.work.cleanup()

    @staticmethod
    def space():
        return ['unshare', '--user', '--map-root-user', '--map-auto']

    def start(self, *arguments):
        return subprocess.run([*self.space(), str(self.starter), *arguments], capture_output=True, text=True)

    def app(self, groups='30001', network='0'):
        folder = Path(self.work.name)
        with open(folder / 'secret') as held:
            os.set_inheritable(held.fileno(), True)
            done = subprocess.run([*self.space(), str(self.starter), '20007', groups, network, '/usr/bin/python3',
                                   str(folder / 'try.py'), json.dumps(IOCTLS), str(folder / 'secret'),
                                   str(held.fileno())], capture_output=True, text=True, pass_fds=[held.fileno()])
        self.assertEqual(done.returncode, 0, done.stderr)
        return json.loads(done.stdout)

    def test_an_app_has_its_own_user_and_no_way_back(self):
        app = self.app('30001,30002')
        self.assertEqual(app['uid'], [20007] * 3)
        self.assertEqual(app['gid'], [20007] * 3)
        self.assertEqual(app['groups'], [30001, 30002])
        none = '0' * 16
        self.assertEqual(app['status'], {'CapEff': none, 'CapPrm': none, 'CapBnd': none,
                                         'NoNewPrivs': '1', 'Seccomp': '2'})
        self.assertEqual((app['oom'], app['processes']), ('1000', 64))
        self.assertEqual(app['setuid'], EPERM)
        self.assertEqual((app['secret'], app['program']), (EACCES, EACCES))
        self.assertFalse([name for name in app['open'] if 'secret' in name], 'a descriptor of the starter')
        for name in ('ptrace', 'unshare', 'mount', 'perf'):
            self.assertEqual(app[name], EPERM, name)

    def test_the_network_is_a_permission_and_other_sockets_none(self):
        for network, inet in (('0', EACCES), ('1', 0)):
            app = self.app(network=network)
            self.assertEqual(app['AF_UNIX'], 0)
            for name in ('AF_INET', 'AF_INET6', 'AF_NETLINK'):
                self.assertEqual(app[name], inet, name)
            for name in ('AF_PACKET', 'AF_ALG', 'AF_BLUETOOTH'):
                self.assertEqual(app[name], EACCES, name)

    def test_buttons_and_mixer_stay_the_players(self):
        app = self.app()
        for name in IOCTLS:
            self.assertEqual(app[name], ENOTTY if name in FREE else EPERM, name)

    def test_a_wrong_start_starts_nothing(self):
        for wrong in (['0', '30001', '0'], ['1000', '30001', '0'], ['20007', '0', '0'], ['20007', '30001,6', '0'],
                      ['20007', '30001', '2'], ['20007x', '30001', '0'], ['20007', '30001', '']):
            done = self.start(*wrong, '/usr/bin/true')
            self.assertEqual(done.returncode, 126, wrong)
        self.assertEqual(self.start('20007', '30001', '0', '/usr/bin/true').returncode, 0)
        self.assertEqual(self.start('20007', '30001', '0', '/nothing').returncode, 126)
        # Without root it can't become the app's user, and says so instead of starting it.
        self.assertEqual(subprocess.run([str(self.starter), '20007', '30001', '0', '/usr/bin/true'],
                                        capture_output=True).returncode, 126)


if __name__ == '__main__':
    unittest.main()
