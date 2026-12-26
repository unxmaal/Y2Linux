"""keys.py <project> <output> <lastfm secret> <report secret>: write the owner's key files that
post-build installs, checked as tools/production/build.py checks them. An absent secret gives no
file; the paths are always given, so the owner's own folder is never looked at."""
import sys
from pathlib import Path


def install(out, lastfm, report):
    from tools.production.build import lastfm_key, report_upload_key
    lastfm_key(Path(out), Path(lastfm))
    report_upload_key(Path(out), Path(report))


if __name__ == '__main__':
    sys.path.insert(0, sys.argv[1])
    install(*sys.argv[2:])
