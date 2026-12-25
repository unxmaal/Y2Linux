"""The state folder is made at boot, before the player that watches it starts."""
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
INIT = ROOT / 'buildroot/board/y2/production-overlay/etc/init.d'
PACKAGE = ROOT / 'buildroot/package/reborn'
SCRIPT = INIT / 'S02y2-data'
LIVE = '/run/y2-live'
BEFORE = 'chmod 700 /run/y2/factory /run/y2/leases /run/wpa_supplicant'
MISSING = 'S02y2-data has no /run/y2-live'


class LiveFolder(unittest.TestCase):
    def test_the_folder_is_made_for_its_group(self):
        lines = [line for line in SCRIPT.read_text().splitlines() if LIVE in line]
        self.assertEqual(len(lines), 2, MISSING)
        for line in lines:
            # Nothing but these forms is ever run, so the real /run cannot be touched.
            self.assertRegex(line, r'\A(mkdir -p|chmod [0-7]{3,4}) /run/y2-live\Z')
        for before in (None, 0o700):
            with self.subTest(before=before), tempfile.TemporaryDirectory() as temp:
                self.assertRegex(temp, r'\A[\w./-]+\Z')
                folder = Path(temp) / 'y2-live'
                if before is not None:
                    folder.mkdir()
                    folder.chmod(before)
                script = '\n'.join(['set -eu', 'umask 077', *lines]).replace('/run/', temp + '/')
                subprocess.run(['sh', '-c', script], check=True, timeout=30)
                self.assertEqual(folder.stat().st_mode & 0o7777, 0o750)

    def test_the_folder_is_made_before_the_player_starts(self):
        files = [path for folder in (INIT, PACKAGE) for path in folder.iterdir() if path.is_file()]
        names = sorted(path.name for path in files)
        self.assertLess(names.index('S02y2-data'), names.index('S90reborn'))
        naming = [path for path in files if LIVE.encode() in path.read_bytes()]
        self.assertEqual(naming, [SCRIPT], MISSING)

    def test_the_lines_follow_the_other_folders(self):
        lines = SCRIPT.read_text().splitlines()
        after = lines.index(BEFORE) + 1
        self.assertEqual(lines[after:after + 2], ['mkdir -p ' + LIVE, 'chmod 750 ' + LIVE], MISSING)


if __name__ == '__main__':
    unittest.main()
