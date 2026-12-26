"""Apply the reviewed kernel patches; each base and result must have its recorded hash."""
import hashlib, json, pathlib, subprocess, sys
src, patches = map(pathlib.Path, sys.argv[1:])
sha = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
for spec in json.loads((patches/'manifest.json').read_text())['overlays']:
    path = src/spec['path']
    if sha(path) != spec['base_sha256']: sys.exit('base mismatch: '+spec['path'])
    patch = (patches/spec['patch']).read_bytes()
    subprocess.run(['patch','--batch','--fuzz=0',str(path)], input=patch, check=True,
                   stdout=subprocess.DEVNULL)
    if sha(path) != spec['result_sha256']: sys.exit('result mismatch: '+spec['path'])
