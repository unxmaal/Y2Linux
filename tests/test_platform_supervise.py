"""platform-supervise: the services it runs, on a copy of the script with stand-in programs."""
# SPDX-License-Identifier: GPL-2.0-only
import json
import os
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

SCRIPT = (Path(__file__).resolve().parent.parent
          / "buildroot/board/y2/production-overlay/usr/libexec/y2/platform-supervise")


class Supervise(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        for name in ("sbin", "run", "bin"):
            (self.root / name).mkdir()
        text = SCRIPT.read_text()
        for old, new in (("/usr/sbin/", f"{self.root}/sbin/"), ("/run/y2/", f"{self.root}/run/"),
                         ("/data/", f"{self.root}/data/"), ("sleep $((", f"{self.root}/bin/sleep $((")):
            self.assertIn(old, text)
            text = text.replace(old, new)
        self.script = self.root / "platform-supervise"
        self.script.write_text(text)
        # The back-off only records its length.
        self.program("bin/sleep", f'echo "$1" >>{self.root}/sleeps')

    def program(self, name, body):
        path = self.root / name
        path.write_text(f"#!/bin/sh\n{body}\n")
        path.chmod(0o755)

    def service(self, name, end="exec sleep 30"):
        """A stand-in that records its arguments, NUL after each, one line for each start."""
        self.program(f"sbin/{name}", f"{{ for a; do printf '%s\\0' \"$a\"; done; echo; }}"
                     f" >>{self.root}/{name}.calls\necho out; echo err >&2\n{end}")

    def calls(self, name):
        path = self.root / f"{name}.calls"
        return path.read_bytes() if path.exists() else b""

    def start(self, *pair):
        process = subprocess.Popen(["/bin/sh", str(self.script), *pair], start_new_session=True,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(self.end_group, process)
        return process

    @staticmethod
    def end_group(process):
        # The supervisor leads its own group, so its children go with it.
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        process.wait(timeout=10)

    def wait_for(self, done, process):
        deadline = time.monotonic() + 10
        while not done():
            if process.poll() is not None:
                self.fail(f"the supervisor ended with exit code {process.returncode}")
            self.assertLess(time.monotonic(), deadline, "timed out")
            time.sleep(0.01)

    def running(self, name, process):
        """The pid in the service's pid file, once the stand-in has written its output."""
        pid, log = self.root / f"run/{name}.pid", self.root / f"run/{name}-last.log"
        self.wait_for(lambda: pid.exists() and pid.read_text().endswith("\n")
                      and log.exists() and log.read_text() == "out\nerr\n", process)
        return int(pid.read_text())

    @staticmethod
    def alive(pid):
        try:
            return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
        except FileNotFoundError:
            return False

    def test_apps_starts_the_launcher_without_arguments(self):
        self.service("mogrix-appd")
        self.service("y2-platform")
        process = self.start("apps", "mogrix-appd")
        self.running("apps", process)
        self.assertEqual(self.calls("mogrix-appd"), b"\n")
        self.assertEqual(self.calls("y2-platform"), b"")

    def test_it_is_started_again_after_a_crash(self):
        self.service("mogrix-appd", "exit 7")
        process = self.start("apps", "mogrix-appd")
        self.assertEqual(process.wait(timeout=10), 1, "exit code")
        self.assertEqual(self.calls("mogrix-appd"), b"\n" * 5)
        self.assertEqual((self.root / "sleeps").read_text().split(), ["2", "4", "6", "8", "10"])
        self.assertEqual(json.loads((self.root / "run/apps-supervisor.json").read_text()),
                         {"state": "Failed", "reason": "restart_budget_exhausted", "exits": 5})

    def test_the_power_service_is_never_given_up(self):
        # It shuts the player down at a low battery: 40 quick crashes, the last waits a minute each.
        self.service("y2-platform", "exit 7")
        process = self.start("power", "power-daemon")
        sleeps = self.root / "sleeps"
        self.wait_for(lambda: sleeps.exists() and len(sleeps.read_text().split()) >= 40, process)
        self.assertEqual(sleeps.read_text().split()[:40],
                         [str(min(2 * n, 60)) for n in range(1, 41)])

    def test_stop_ends_it(self):
        self.service("mogrix-appd")
        process = self.start("apps", "mogrix-appd")
        child = self.running("apps", process)
        self.assertTrue(self.alive(child))
        process.terminate()
        self.assertEqual(process.wait(timeout=10), 0)
        deadline = time.monotonic() + 10
        while self.alive(child):
            self.assertLess(time.monotonic(), deadline, "the launcher is still running")
            time.sleep(0.01)
        self.assertEqual(self.calls("mogrix-appd"), b"\n")

    def test_an_unknown_pair_is_refused(self):
        self.service("mogrix-appd")
        self.service("y2-platform")
        for pair in (("apps", "service-daemon"), ("power", "mogrix-appd"), ("other", "other")):
            process = self.start(*pair)
            self.assertEqual(process.wait(timeout=10), 2, pair)
        self.assertEqual(self.calls("mogrix-appd") + self.calls("y2-platform"), b"")

    def test_the_platform_services_start_as_before(self):
        for name, command in (("power", "power-daemon"), ("readiness", "service-daemon"),
                              ("ssh", "ssh-daemon"), ("tailnet", "tailnet-daemon")):
            with self.subTest(name):
                self.service("y2-platform")
                (self.root / "y2-platform.calls").unlink(missing_ok=True)
                process = self.start(name, command)
                self.running(name, process)
                self.assertEqual(self.calls("y2-platform"), command.encode() + b"\0\n")
                process.terminate()
                self.assertEqual(process.wait(timeout=10), 0)


class Keep(unittest.TestCase):
    def keep(self, root, *arguments):
        """Run the script's own `keep` on a folder standing in for the player's root."""
        body = re.search(r'^keep\(\) \{\n.*?^\}\n', SCRIPT.read_text(), re.M | re.S).group(0)
        body = body.replace('/data/', '%s/data/' % root).replace('/run/y2/', '%s/run/' % root)
        subprocess.run(['sh', '-euc', 'name=usb\n' + body + 'keep "$@"', 'keep', *arguments], check=True)

    def test_a_row_for_each_exit_and_the_last_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'data').mkdir()
            (root / 'run').mkdir()
            (root / 'data/.y2data-schema').write_text('1\n')
            (root / 'run/usb-last.log').write_text('x' * 20000 + 'the reason\n')
            self.keep(root, '139', '1', '12', '340')
            self.keep(root, '1', '2', '3', '350')
            logs = root / 'data/logs/session'
            rows = [json.loads(line) for line in (logs / 'service-usb-exits.jsonl').read_text().splitlines()]
            self.assertEqual([(row['status'], row['attempt'], row['ran_s']) for row in rows], [(139, 1, 12), (1, 2, 3)])
            last = (logs / 'service-usb-last.log').read_text()
            self.assertTrue(last.endswith('the reason\n') and len(last) == 16384)
            (logs / 'service-usb-exits.jsonl').write_text('{}\n' * 11000)
            self.keep(root, '1', '3', '3', '360')
            self.assertEqual(len((logs / 'service-usb-exits.jsonl').read_text().splitlines()), 1)

    def test_nothing_is_written_before_y2data_is_there(self):
        with tempfile.TemporaryDirectory() as directory:
            (Path(directory) / 'data').mkdir()
            self.keep(directory, '1', '1', '1', '1')
            self.assertFalse((Path(directory) / 'data/logs').exists())


if __name__ == '__main__':
    unittest.main()
