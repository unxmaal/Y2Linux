"""tools/reports/sleep_replay.py: the journal it takes out of a report and what it answers."""
import importlib.util
import io
import tarfile
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

REPO = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('sleep_replay', REPO / 'tools/reports/sleep_replay.py')
sleep_replay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sleep_replay)


class SleepReplay(unittest.TestCase):
    def replay(self, name, data, code=0):
        given = []

        def run(command, cwd, env):
            given.append(Path(env['Y2_SLEEP_JOURNAL']).read_bytes())
            return SimpleNamespace(returncode=code)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / name
            path.write_bytes(data)
            return sleep_replay.replay(path, run), given

    def report(self, name):
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode='w:gz') as archive:
            info = tarfile.TarInfo(name)
            info.size = 3
            archive.addfile(info, io.BytesIO(b'{}\n'))
        return out.getvalue()

    def test_a_report_or_a_journal_is_replayed(self):
        self.assertEqual(self.replay('a.tar.gz', self.report(sleep_replay.JOURNAL)), (0, [b'{}\n']))
        self.assertEqual(self.replay('a.jsonl', b'{"a": 1}\n'), (0, [b'{"a": 1}\n']))

    def test_a_difference_and_a_report_without_a_journal_fail(self):
        self.assertEqual(self.replay('a.jsonl', b'{}\n', code=101)[0], 1)
        self.assertEqual(self.replay('a.tar.gz', self.report('report.json')), (2, []))

    def test_the_test_it_runs_exists(self):
        source = REPO / 'platform/crates/y2-platform/src/commands/suspend/replay_tests.rs'
        self.assertIn('fn %s()' % sleep_replay.TEST.rsplit('::', 1)[1], source.read_text())


if __name__ == '__main__':
    unittest.main()
