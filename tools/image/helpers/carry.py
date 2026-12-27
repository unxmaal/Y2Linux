"""carry.py <package> <build dir> <output> <dest>: copy into dest what the final step needs of one
package: its stamps and file lists, and of its per-package folders the files those lists name, with
the folders that the third-party packages do not have. Names anything of its own the lists miss."""
import filecmp, os, shutil, sys
from pathlib import Path
pkg, build, B, dest = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3]), Path(sys.argv[4])
SYSROOT = 'arm-buildroot-linux-gnueabihf/sysroot'
to = dest/'build'/build.name
to.mkdir(parents=True)
kept = [f for f in build.iterdir() if f.name.startswith(('.stamp_', '.files-list'))]
assert any(f.name == '.stamp_installed' for f in kept), 'no stamp in %s' % build
for f in kept:
    shutil.copy2(f, to/f.name)
listed = {'target': set(), 'host': set()}
for name, sub, prefix in (('.files-list.txt', 'target', ''), ('.files-list-host.txt', 'host', ''),
                          ('.files-list-staging.txt', 'host', SYSROOT + '/')):
    if (build/name).is_file():
        for line in (build/name).read_text(errors='surrogateescape').splitlines():
            owner, _, rel = line.partition(',')
            assert owner == pkg, line
            listed[sub].add(prefix + os.path.normpath(rel))
others = [p for p in (B/'per-package').iterdir() if p.name != pkg]
for sub in ('target', 'host'):
    src, out = B/'per-package'/pkg/sub, dest/'per-package'/pkg/sub
    out.mkdir(parents=True)
    def folder(rel):
        if rel in ('', '.') or (out/rel).is_dir(): return
        folder(os.path.dirname(rel))
        (out/rel).mkdir()
        shutil.copystat(src/rel, out/rel)
    for rel in sorted(listed[sub]):
        if not os.path.lexists(src/rel): continue  # removed again by a later step of the install
        folder(os.path.dirname(rel))
        shutil.copy2(src/rel, out/rel, follow_symlinks=False)
    unlisted, changed = [], []
    for d, dirs, files in os.walk(src):
        links = [n for n in dirs if os.path.islink(os.path.join(d, n))]
        for n in dirs:
            rel = os.path.relpath(os.path.join(d, n), src)
            if n not in links and not any((o/sub/rel).is_dir() for o in others):
                folder(rel)
        for n in files + links:
            rel = os.path.relpath(os.path.join(d, n), src)
            if rel not in listed[sub] and not any(os.path.lexists(o/sub/rel) for o in others):
                unlisted.append(rel)
    print('carry %s %s: %d listed, %d new but not listed %s'
          % (pkg, sub, len(listed[sub]), len(unlisted), sorted(unlisted)[:8]))
