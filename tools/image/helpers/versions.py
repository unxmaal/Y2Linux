"""versions.json as tools/production/build.py main() writes it, without git, its update_sequence
raised by build.py's --image-number, and its edition: public or private."""
import json, re, sys
from pathlib import Path
project, reborn, out = map(Path, sys.argv[1:4])
commit, reborn_commit, number, edition = sys.argv[4:8]
sys.path.insert(0, str(project))
from tools.production.application import source_version
makefile = (project/'.cache/sources/linux-6.18/Makefile').read_text()
base = '.'.join(re.search(r'^' + k + r' = (\d+)$', makefile, re.M).group(1)
                for k in ('VERSION', 'PATCHLEVEL', 'SUBLEVEL'))
config = (project/'kernel/config/production.config').read_text()
local = re.search(r'^CONFIG_LOCALVERSION="([^"]+)"$', config, re.M).group(1)
v = {**json.loads((project/'tools/production/release.json').read_text()), 'layout_version': 1,
     'kernel_version': base + local, 'data_schema_version': 1,
     'reborn_version': source_version((reborn/'Cargo.toml').read_text()),
     'build_git_commit': commit, 'reborn_source_commit': reborn_commit, 'edition': edition}
v['update_sequence'] += int(number)
out.write_text(json.dumps(v, indent=2) + '\n')
