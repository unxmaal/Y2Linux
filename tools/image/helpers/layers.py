"""layers.py plan <buildroot> <its archive> <external tree> <out>: divide the third-party packages
into the layers they are built in, one on the other, and prove that this changes none of them.
layers.py archives <out> <download folder>: give each layer the archives of its packages.

LAYERS names, per layer, packages to build there; what they depend on comes with them. Whatever no
layer names is built in the last one, so a new package builds that one again and no other. A layer
is given only what its packages read: <out>/<n>/project is its part of the project's folder, with
its configuration, <out>/<n>/packages its list, <out>/<n>/removed the files
of Buildroot's that the project took out.

Buildroot decides a package's options from the whole configuration. A package that has less of it
than the image would be built otherwise and say nothing. So the plan prints every variable of every
package's recipe twice, as its layer sees it and as the whole configuration does, and fails when
one differs."""
from concurrent.futures import ThreadPoolExecutor
import filecmp, json, os, re, shutil, subprocess, sys, tarfile, tempfile
from pathlib import Path

LAYERS = [
    # The toolchain, and the tools for this machine that most packages are built with.
    ['toolchain', 'host-python3', 'host-meson', 'host-cmake', 'host-pkgconf', 'host-libtool',
     'host-automake', 'host-bison', 'host-flex', 'host-fakeroot', 'host-patchelf'],
    # Slow and seldom changed.
    ['mesa3d', 'libglib2', 'openssl', 'util-linux', 'sqlite', 'libcurl'],
    # Sound, video, Bluetooth and Wi-Fi.
    ['ffmpeg', 'bluez-alsa', 'bluez5_utils', 'alsa-plugins', 'wpa_supplicant'],
    # The system.
    ['busybox', 'openssh', 'dropbear', 'initscripts', 'ifupdown-scripts', 'ca-certificates',
     'strace', 'libsodium', 'iw', 'iperf3', 'exfatprogs', 'host-e2fsprogs'],
]
DEFCONFIG = 'y2_production_defconfig'
# What only the root's step reads. A layer's packages do not, or the comparison fails.
ROOT_ONLY = re.compile(r'BR2_(ROOTFS_|TARGET_ROOTFS_|EXTERNAL|DEFCONFIG)')
# Not what a package is built from: those that depend on it, and Buildroot's note (__X) of a list it
# has already worked out.
REVERSE = re.compile(r'_(FINAL_RECURSIVE_)?RDEPENDENCIES(__X)?$|_FINAL_RECURSIVE_DEPENDENCIES__X$')
NAMED = re.compile(r'(?:# )?(BR2_\w+)(?:=| is not set$)')


def closure(names, depends):
    seen, todo = set(), list(names)
    while todo:
        name = todo.pop()
        if name not in seen:
            seen.add(name)
            todo += depends.get(name, ())
    return seen


def divide(packages, depends, layers=LAYERS):
    """package -> its layer's number; the last is for all that no layer names."""
    every = closure(packages, depends)
    unknown = sorted({name for layer in layers for name in layer} - every)
    if unknown:
        raise SystemExit('layers.py: LAYERS names packages the image does not have: ' + ' '.join(unknown))
    where = {}
    for number, names in enumerate(layers):
        for name in closure(names, depends):
            where.setdefault(name, number)
    for name in every:
        where.setdefault(name, len(layers))
    return where


def symbols(folder):
    """The options a package's folder defines."""
    return {name for path in Path(folder).rglob('Config.in*')
            for name in re.findall(r'^\s*(?:menu)?config\s+(BR2_\w+)', path.read_text(), re.M)}


def layer_config(lines, owner, number):
    """The lines of the whole .config that layer <number> is given."""
    out = []
    for line in lines:
        name = NAMED.match(line)
        if not name or ROOT_ONLY.match(name[1]):
            continue
        layer = owner.get(name[1], None if name[1].startswith('BR2_PACKAGE_') else 0)
        if layer is not None and layer <= number:
            out.append(line)
    return out


def differences(part, whole):
    return sorted(name for name in part.keys() | whole.keys()
                  if not REVERSE.search(name) and part.get(name) != whole.get(name))


def prefix(package):
    return package.upper().replace('-', '_').replace('.', '_') + '_'


def recipes(text, packages, others=()):
    """package -> {variable: value}, from printvars; a value may have many lines. others: packages
    whose names may begin with one of these, as bluez5_utils-headers does."""
    prefixes = sorted(((prefix(p), p) for p in {*packages, *others}), key=lambda x: -len(x[0]))
    out, last = {p: {} for p in packages}, None
    for line in text.splitlines():
        name, equals, value = line.partition('=')
        owner = next((p for start, p in prefixes if name.startswith(start)), None) \
            if equals and re.fullmatch(r'[A-Z][\w.-]*', name) else None
        if owner:
            last = (owner, name) if owner in out else None
            if last:
                out[owner][name] = value
        elif last:
            out[last[0]][last[1]] += '\n' + line
    return out


class Buildroot:
    def __init__(self, source, external):
        self.source, self.external = source, external

    def make(self, output, *words):
        done = subprocess.run(['make', '-s', '--no-print-directory', '-C', self.source, f'O={output}',
                               f'BR2_EXTERNAL={self.external}', *words], text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if done.returncode:
            sys.stderr.write((done.stdout + done.stderr)[-6000:])
            raise SystemExit(f'layers.py: make {words[0]} failed')
        return done.stdout

    def recipes(self, output, packages):
        wanted = ' '.join(prefix(p) + '%' for p in packages)
        every = {path.stem for path in (self.source / 'package').rglob('*.mk')}
        return recipes(self.make(output, 'printvars', 'VARS=' + wanted), packages,
                       every | {'host-' + name for name in every})


def files(folder):
    return {p.relative_to(folder) for p in folder.rglob('*') if p.is_symlink() or not p.is_dir()}


def same(a, b):
    if a.is_symlink() or b.is_symlink():
        return a.is_symlink() and b.is_symlink() and os.readlink(a) == os.readlink(b)
    return filecmp.cmp(a, b, shallow=False) and a.stat().st_mode == b.stat().st_mode


def changed_folders(source, original, folders):
    """Of these package folders the ones the project changed."""
    out = []
    for folder in folders:
        mine, theirs = files(source / folder), files(original / folder)
        if mine != theirs or not all(same(source / folder / f, original / folder / f) for f in mine):
            out.append(folder)
    return out


def copy(src, dst):
    """A folder is laid over what is there, as COPY does."""
    for path in sorted(files(src)) if src.is_dir() else [None]:
        to = dst / path if path else dst
        to.parent.mkdir(parents=True, exist_ok=True)
        if to.is_symlink():
            to.unlink()
        shutil.copy2(src / path if path else src, to, follow_symlinks=False)


def plan(source, archive, external, out, layers=LAYERS):
    work = Path(tempfile.mkdtemp(prefix='layers-'))
    whole = Buildroot(source, external)
    whole.make(work / 'whole', DEFCONFIG)
    config = (work / 'whole/.config').read_text().splitlines()
    info = {name: about for name, about in json.loads(whole.make(work / 'whole', 'show-info')).items()
            if about['type'] != 'rootfs'}
    packages = whole.make(work / 'whole', 'printvars', 'VARS=PACKAGES').strip().partition('=')[2].split()
    depends = {name: about['dependencies'] for name, about in info.items()}
    where = divide(packages, depends, layers)
    last = len(layers)

    folder_of = {}     # a package's folder -> the first layer that builds from it
    for name, number in where.items():
        folder = os.path.relpath(source / info[name]['package_dir'], source)
        if (external / 'package').resolve() in (source / folder).resolve().parents:
            folder = external / 'package' / (source / folder).resolve().name
        folder_of[folder] = min(number, folder_of.get(folder, last))
    owner = {}
    for folder, number in folder_of.items():
        for symbol in symbols(source / folder):
            owner[symbol] = min(number, owner.get(symbol, last))
    # An option of no package of ours, such as our choice of codecs, goes to the first that reads it.
    texts = {folder: ' '.join(p.read_text(errors='replace') for p in (source / folder).rglob('*')
                              if p.suffix == '.mk') for folder in folder_of}
    for line in config:
        name = NAMED.match(line)
        if name and line.endswith('=y') and name[1].startswith('BR2_PACKAGE_') and name[1] not in owner:
            readers = [folder_of[f] for f, text in texts.items() if re.search(rf'\b{name[1]}\b', text)]
            owner[name[1]] = min(readers, default=last)

    with tarfile.open(archive) as t:
        t.extractall(work, filter='fully_trusted')
    original = work / archive.name.removesuffix('.tar.xz')
    # The first layer has the project's Buildroot, with the original of what later layers change.
    late = {f: n for f, n in folder_of.items() if n and isinstance(f, str) and f.startswith('package/')}
    rest = [str(p.relative_to(source)) for p in (source / 'package').iterdir()
            if p.is_dir() and str(p.relative_to(source)) not in map(str, folder_of)]
    late.update({f: last for f in rest})
    changed = changed_folders(source, original, sorted(late))
    inside = source.relative_to(external.parent)
    first = out / '0/project' / inside
    gone = {number: [] for number in range(last + 1)}
    copy(source, first)
    for folder in changed:
        shutil.rmtree(first / folder)
        if (original / folder).is_dir():
            copy(original / folder, first / folder)
        copy(source / folder, out / str(late[folder]) / 'project' / inside / folder)
        gone[late[folder]] += [inside / folder / f for f in files(original / folder) - files(source / folder)]

    # The external tree's files, each where the first package that reads it is.
    given = {external / 'external.desc': 0, external / 'external.mk': 0}
    for folder, number in folder_of.items():
        if isinstance(folder, Path):
            given.update({p: number for p in folder.rglob('*') if p.is_file()})
    for line in config:
        name = NAMED.match(line)
        for path in re.findall(r'\$\(BR2_EXTERNAL_\w+_PATH\)/([^"\s]+)', line) if name else ():
            if name[1] in owner and (external / path).is_file():
                given[external / path] = min(owner[name[1]], given.get(external / path, last))
    ours = external.relative_to(external.parent)
    for path in sorted(external.rglob('*')):
        if path.relative_to(external).parts[0] in ('patches', 'inputs.lock.json'):
            continue  # read already: Buildroot's own folders have them
        if path.is_file() and path.name not in ('Config.in', DEFCONFIG) or path in given:
            copy(path, out / str(given.get(path, last)) / 'project' / ours / path.relative_to(external))
    menu = (external / 'Config.in').read_text().splitlines(True)
    ready = {folder.name: number for folder, number in folder_of.items() if isinstance(folder, Path)}
    for folder in (external / 'package').iterdir():
        ready.setdefault(folder.name, min((owner.get(name, last) for name in symbols(folder)), default=last))
    for path in (external / 'package').glob('*/Config.in'):
        copy(path, out / str(ready.get(path.parent.name, last)) / 'project' / ours / path.relative_to(external))
    for number in range(last + 1):
        top = out / str(number) / 'project' / ours
        (top / 'configs').mkdir(parents=True)
        names = [re.search(r'/package/([^/]+)/Config\.in"', line) for line in menu]
        (top / 'Config.in').write_text(''.join(
            line for line, name in zip(menu, names) if not name or ready.get(name[1], last) <= number))
        if number == last:
            copy(external / 'configs' / DEFCONFIG, top / 'configs' / DEFCONFIG)
        else:
            (top / 'configs' / DEFCONFIG).write_text('\n'.join(layer_config(config, owner, number)) + '\n')
        (out / str(number) / 'packages').write_text(''.join(
            p + '\n' for p in sorted(where) if where[p] == number))
        (out / str(number) / 'removed').write_text(''.join(sorted(f'{path}\n' for path in gone[number])))
        (out / str(number) / 'archives').write_text(''.join(sorted(
            {info[p]['dl_dir'] + '\n' for p in where if where[p] == number and info[p].get('downloads')})))
    check(work, out, inside, ours, where, last)
    for number in range(last + 1):
        names = sorted(p for p in where if where[p] == number)
        print(f'layer {number}: {len(names)} packages: {" ".join(names)}')
    shutil.rmtree(work)


def check(work, out, inside, ours, where, last):
    """Lay the layers on each other, as the build does, and compare each one's recipes."""
    def look(number):
        tree = work / f'tree-{number}'
        for below in range(number + 1):
            copy(out / str(below) / 'project', tree)
            for path in (out / str(below) / 'removed').read_text().splitlines():
                (tree / path).unlink()
        br = Buildroot(tree / inside, tree / ours)
        br.make(tree / 'out', DEFCONFIG)
        found = br.recipes(tree / 'out', [p for p in where if where[p] == number or number == last])
        return {package: {name: value.replace(str(tree), '') for name, value in recipe.items()}
                for package, recipe in found.items()}
    with ThreadPoolExecutor(min(4, os.cpu_count())) as pool:
        *parts, whole = pool.map(look, range(last + 1))
    bad, seen = [], {package: recipe for part in parts for package, recipe in part.items()}
    for package in sorted(seen):
        if not whole[package]:
            bad.append(f'{package}: no recipe')
        for name in differences(seen[package], whole[package]):
            bad.append(f'{package} in layer {where[package]}: {name}\n    there: {seen[package].get(name)}\n'
                       f'    whole: {whole[package].get(name)}')
    if bad:
        raise SystemExit('layers.py: built in its layer a package would not be the image\'s. Name what it '
                         'needs, or the package, in another layer of LAYERS:\n' + '\n'.join(bad))
    print(f'compared {len(seen)} recipes, {sum(len(whole[p]) for p in seen)} variables')


def archives(out, downloads):
    done = set()
    for folder in sorted((p for p in out.iterdir() if p.name.isdigit()), key=lambda p: int(p.name)):
        (folder / 'dl').mkdir()
        for name in (folder / 'archives').read_text().split():
            if name in done:
                continue
            done.add(name)
            if not (downloads / name).is_dir():
                raise SystemExit(f'layers.py: no archive of {name} in the download folder')
            copy(downloads / name, folder / 'dl' / name)


if __name__ == '__main__':
    {'plan': plan, 'archives': archives}[sys.argv[1]](*map(Path, sys.argv[2:]))
