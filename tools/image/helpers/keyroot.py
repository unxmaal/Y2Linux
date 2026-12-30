"""keyroot.py <build folder>: in the packaging container, put the key files into the root.

The values come as one JSON object on stdin, read once; they are put into no program's
environment or arguments. Nothing on stdin, or no stdin, means no keys.

The root left BuildKit without keys. Here its tar is unpacked under Buildroot's fakeroot, the
files are rendered into it, and the tar and the ext4 are made again with Buildroot's commands,
settings and time (fs/common.mk, fs/tar/tar.mk, fs/ext2/ext2.mk). First they are made with
nothing added: unless that gives the same bytes, nothing is changed. Everything holding a value
is in this container's own file system, which goes with the container."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import key_files  # noqa: E402

VERSIONS = 'etc/y2linux/versions.json'
PREFIX = 'BR2_TARGET_ROOTFS_'
# fs/tar/tar.mk
TAR = ('(cd "$1" && find -print0 | LC_ALL=C sort -z | tar '
       '--pax-option=exthdr.name=%d/PaxHeaders/%f,atime:=0,ctime:=0 -cf "$2" --null '
       "--xattrs-include='*' --no-recursion -T - --numeric-owner)")


def settings(config):
    values = {}
    for line in config.splitlines():
        if line.startswith(PREFIX):
            name, _, value = line.partition('=')
            values[name.removeprefix(PREFIX)] = value.removeprefix('"').removesuffix('"')
    return values


def mkfs(config, tree, image):
    """The mkfs command of fs/ext2/ext2.mk for this Buildroot configuration."""
    values = settings(config)
    def get(name):
        if name not in values:
            raise SystemExit(f'keys: {PREFIX}{name} is not in the Buildroot configuration')
        return values[name]
    if get('TAR_OPTIONS'):
        raise SystemExit(f'keys: {PREFIX}TAR_OPTIONS is set; the remake does not know it')
    return ['mkfs.ext' + get('EXT2_GEN'), '-d', str(tree), '-N', get('EXT2_INODES'),
            '-m', get('EXT2_RESBLKS'), '-L', get('EXT2_LABEL'), '-I', get('EXT2_INODE_SIZE'),
            *shlex.split(get('EXT2_MKFS_OPTIONS')), str(image), get('EXT2_SIZE')]


def add(tree, rendered):
    """Write the files into the tree, readable by their owner only (root, under fakeroot)."""
    for target, text in rendered.items():
        path = Path(tree) / target
        if not path.parent.is_dir():
            path.parent.mkdir()
            path.parent.chmod(0o755)
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(fd, 'w') as file:
            os.fchmod(file.fileno(), 0o600)
            file.write(text)


def entries(archive):
    found = {}
    with tarfile.open(archive) as tar:
        for member in tar:
            body = tar.extractfile(member).read() if member.isreg() else b''
            found[member.name.removeprefix('./')] = (
                member.type, member.mode, member.uid, member.gid, member.linkname,
                member.devmajor, member.devminor, member.mtime,
                sorted(member.pax_headers.items()) if member.isreg() else None,
                hashlib.sha256(body).hexdigest())
    return found


def check(old, new, rendered, versions=None):
    """The new root is the old one plus exactly the rendered files, root:root 0600, and versions.json
    with this content."""
    before, after = entries(old), entries(new)
    if rendered.keys() & before.keys():
        raise SystemExit('keys: the root from the build already holds a key file')
    folders = {target.rsplit('/', 1)[0] for target in rendered} - before.keys()
    wrong = [f'gone: {name}' for name in before.keys() - after.keys()]
    wrong += [f'changed: {name}' for name in before.keys() & after.keys()
              if before[name][:8] != after[name][:8] or after[name][9] != (
                  hashlib.sha256(versions.encode()).hexdigest() if versions and name == VERSIONS else before[name][9])]
    wrong += [f'added: {name}' for name in
              after.keys() - before.keys() - rendered.keys() - folders]
    wrong += [f'not a folder of root with mode 755: {name}' for name in folders
              if after.get(name, ())[:4] != (tarfile.DIRTYPE, 0o755, 0, 0)]
    for target, text in rendered.items():
        entry = after.get(target)
        if (not entry or entry[:4] != (tarfile.REGTYPE, 0o600, 0, 0)
                or entry[9] != hashlib.sha256(text.encode()).hexdigest()):
            wrong.append(f'not root:root 0600 with the rendered content: {target}')
    if wrong:
        raise SystemExit('keys: the remade root is wrong; ' + '; '.join(sorted(wrong)))


def read_values(stream):
    """{variable: value} from the JSON object on stream. A refusal repeats nothing of it."""
    data = stream.read() if stream else ''
    if not data.strip():
        return {}
    try:
        values = json.loads(data)
    except ValueError:
        values = None
    if (not isinstance(values, dict) or not values.keys() <= set(key_files.VARIABLES)
            or not all(isinstance(value, str) for value in values.values())):
        raise SystemExit('keys: stdin is not the JSON object of key variables')
    return values


def same(one, other):
    return subprocess.run(['cmp', '-s', str(one), str(other)]).returncode == 0


def parts_of(build):
    """tools/update/parts.py of the project the build folder is in."""
    sys.path.insert(0, str(Path(build).resolve().parents[1]))
    from tools.update import parts
    return parts


def session(work, build, epoch, config, values):
    """Under fakeroot: unpack, make both images unchanged, add the files, make both again."""
    rendered, images = key_files.render(values), build / 'buildroot/images'
    tree = work / 'tree'
    tree.mkdir()
    subprocess.run(['tar', '-xpf', str(images / 'rootfs.tar'), '-C', str(tree),
                    '--numeric-owner', '--same-owner', '--xattrs', '--xattrs-include=*'],
                   check=True)
    for step in ('same', 'keys'):
        if step == 'keys':
            add(tree, rendered)
            parts_of(build).main(tree, build / 'versions.json')
        # As ROOTFS_REPRODUCIBLE does, for the new files and the folders they changed.
        subprocess.run(['sh', '-c', 'find "$1" -print0 | xargs -0 -r touch -hd "@$2"', 'sh',
                        str(tree), epoch], check=True)
        subprocess.run(['sh', '-c', TAR, 'sh', str(tree), str(work / f'{step}.tar')], check=True)
        subprocess.run(mkfs(config, tree, work / f'{step}.ext2'), check=True,
                       stdout=subprocess.DEVNULL)
        if step == 'same':
            for suffix in ('tar', 'ext2'):
                if not same(work / f'same.{suffix}', images / f'rootfs.{suffix}'):
                    raise SystemExit(f'keys: rootfs.{suffix} made again with nothing added is '
                                     'not the one Buildroot made; no key was added')


def remake(build, values):
    rendered = key_files.render(values)
    key_files.say(rendered)
    if not rendered:
        return
    build = Path(build).resolve()
    images, host = build / 'buildroot/images', build / 'buildroot/host'
    project = build.parents[1]
    epoch = str(json.loads((project / 'buildroot/inputs.lock.json').read_text())
                ['source_date_epoch'])
    env = dict(os.environ, PATH=f'{host}/bin:{host}/sbin:' + os.environ.get('PATH', os.defpath),
               SOURCE_DATE_EPOCH=epoch, E2FSPROGS_FAKE_TIME=epoch, FAKEROOTDONTTRYCHOWN='1',
               LC_ALL='C', TZ='UTC')
    work = Path(tempfile.mkdtemp(prefix='keys-', dir=build))
    try:
        subprocess.run([str(host / 'bin/fakeroot'), '--', sys.executable, __file__, '--session',
                        str(work), str(build), epoch], env=env, check=True,
                       input=json.dumps(values).encode())
        check(images / 'rootfs.tar', work / 'keys.tar', rendered, (build / 'versions.json').read_text())
        for target in rendered:
            said = subprocess.run(['debugfs', '-R', f'stat /{target}', str(work / 'keys.ext2')],
                                  capture_output=True, text=True, check=True).stdout
            words = ' '.join(said.split())
            if not all(part in words for part in ('Mode: 0600', 'User: 0 Group: 0')):
                raise SystemExit(f'keys: {target} is not root:root 0600 in the ext4')
        # rootfs.ext4 is a link to rootfs.ext2.
        for suffix in ('tar', 'ext2'):
            os.replace(work / f'keys.{suffix}', images / f'rootfs.{suffix}')
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == '__main__':
    # First, before any program is started that could read it.
    given = read_values(sys.stdin)
    if sys.argv[1] == '--session':
        work, build, epoch = sys.argv[2:]
        build = Path(build)
        session(Path(work), build, epoch,
                (build / 'buildroot/.config').read_text(), given)
    else:
        remake(sys.argv[1], given)
