#!/usr/bin/env python3
"""The recorded cases of the Rust platform, all of them: fails when a golden on disk was not compared.

    Y2_PLATFORM_RUST=<host build> tests/platform_recorded.py [--without GROUP/CASE]...

unittest alone says OK when a case is skipped or never started. --without names a case that cannot run here
(it must then not have run)."""
import argparse
from pathlib import Path
import sys
import unittest

sys.path[:0] = [str(Path(__file__).resolve().parents[1]), str(Path(__file__).resolve().parent)]
import platform_golden  # noqa: E402

MODULES = ('differential', 'argparse', 'devices', 'observation', 'power_rpc', 'reports', 'suspend')


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('--without', action='append', default=[], metavar='GROUP/CASE')
    a = p.parse_args()
    suite = unittest.defaultTestLoader.loadTestsFromNames(['tests.test_platform_' + name for name in MODULES])
    result = unittest.TextTestRunner(stream=sys.stdout, verbosity=2).run(suite)
    said, problems = platform_golden.counted(a.without)
    print('\n'.join([*problems, said]))
    return 0 if result.wasSuccessful() and not problems else 1


if __name__ == '__main__':
    sys.exit(main())
