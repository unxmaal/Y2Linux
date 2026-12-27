"""kernel_base.py <build> [header...]: fail if an object of the kernel's lower layer comes from a file of ours.

The upper layer builds on these objects with other files of ours, and make would only see by their
times whether one is stale. So none may come from our folders or use a file of them, except the
headers named here, which are part of the lower layer's key. Read from kbuild's own records."""
import os
import re
import sys
from pathlib import Path

OURS = ('drivers/y2/', 'sound/soc/mediatek/mt6582/')
build, allowed = Path(sys.argv[1]), set(sys.argv[2:])
found, objects = [], 0
for record in build.rglob('.*.cmd'):
    text = record.read_text(errors='surrogateescape')
    made = record.parent.relative_to(build) / record.name[1:-4]
    if re.search(r'^source_', text, re.M):
        objects += 1
    for name in re.findall(r'(?<![\w.=-])/[^\s:;)\'"]+', '\n'.join(
            line for line in text.splitlines() if not line.startswith(('cmd_', 'savedcmd_')))):
        name = os.path.normpath(name)
        if name in allowed:
            continue
        if name.startswith(('/project/', *('/src/' + folder for folder in OURS))):
            found.append(f'{made} uses {name}')
for folder in OURS:
    for path in (build / folder).rglob('*'):
        if path.suffix in ('.o', '.ko'):
            found.append(f'{path.relative_to(build)} is in our folder')
if not objects:
    found.append('no object has a record')
if found:
    sys.exit("The kernel's lower layer must not depend on our files:\n" + '\n'.join(sorted(found)))
print(f'kernel base: {objects} object{"s" * (objects != 1)}, none from our files')
