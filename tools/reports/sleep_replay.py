#!/usr/bin/env python3
"""Do the sleep rules of this checkout decide as the player did? Replays the sleep decisions in an error
report's power journal (or a power-journal.jsonl) through the platform's own rules and names each that differs.

  sleep_replay.py REPORT.tar.gz ...
"""
# SPDX-License-Identifier: GPL-2.0-only
import argparse
import os
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

JOURNAL = 'files/data/system/platform/power-journal.jsonl'
PLATFORM = Path(__file__).resolve().parents[2] / 'platform'
TEST = 'commands::suspend::replay_tests::the_journal_given_replays'
COMMAND = ['cargo', 'test', '--offline', '--locked', '-q', '-p', 'y2-platform', '--bin', 'y2-platform', TEST,
           '--', '--exact', '--nocapture']


def journal(path):
    """The report's power journal (None without one); any other file is a journal itself."""
    if not tarfile.is_tarfile(path):
        return path.read_bytes()
    with tarfile.open(path, 'r:*') as archive:
        for info in archive:
            if info.name == JOURNAL and info.isfile():
                return archive.extractfile(info).read()
    return None


def replay(path, run=subprocess.run):
    """0 when every decision is the same, 1 when one differs, 2 without a journal."""
    text = journal(path)
    if text is None:
        print('%s: no %s' % (path, JOURNAL), file=sys.stderr)
        return 2
    with tempfile.NamedTemporaryFile(suffix='.jsonl') as file:
        file.write(text)
        file.flush()
        print(path, flush=True)
        done = run(COMMAND, cwd=PLATFORM, env={**os.environ, 'Y2_SLEEP_JOURNAL': file.name})
    return 1 if done.returncode else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('reports', nargs='+', type=Path)
    return max(replay(path) for path in parser.parse_args(argv).reports)


if __name__ == '__main__':
    sys.exit(main())
