"""What the image's Dockerfile must keep to, read as text, and its two rsync workarounds."""
import ast
import fnmatch
import importlib.util
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from tools.image import contexts

IMAGE = Path(__file__).resolve().parents[1] / 'tools/image'
DIGEST = r'@sha256:[0-9a-f]{64}'
TAB = '\t'
LINKED = TAB * 3 + r'rsync -a --hard-links --link-dest=$(PER_PACKAGE_DIR)/$(pkg)/$(2)/ ' + '\\'
FINAL = TAB * 3 + r'| rsync -a --hard-links --files-from=- --no-R -r $(PER_PACKAGE_DIR) $(3))'


def instructions():
    """(word, rest) of each instruction; a heredoc's body belongs to its RUN."""
    lines = iter((IMAGE / 'Dockerfile').read_text().splitlines())
    out = []
    for line in lines:
        if not line.strip() or line.startswith('#'):
            continue
        while line.endswith('\\'):
            line = line[:-1] + next(lines)
        word, _, rest = line.partition(' ')
        for end in re.findall(r'<<(\w+)', rest):
            for body in lines:
                if body == end:
                    break
                rest += '\n' + body
        out.append((word, rest))
    return out


def runs():
    return [rest for word, rest in instructions() if word == 'RUN']


class Pins(unittest.TestCase):
    def test_syntax_line_is_pinned_and_checks_are_errors(self):
        head = (IMAGE / 'Dockerfile').read_text().splitlines()[:2]
        self.assertRegex(head[0], r'^# syntax=docker/dockerfile:[0-9.]+' + DIGEST + '$')
        self.assertEqual(head[1], '# check=error=true')

    def test_every_from_is_pinned_or_a_stage(self):
        stages = {'scratch'}
        froms = [rest.split() for word, rest in instructions() if word == 'FROM']
        self.assertTrue(froms)
        for parts in froms:
            if parts[0] not in stages:
                self.assertRegex(parts[0], DIGEST)
            if len(parts) == 3:
                stages.add(parts[2])

    def test_a_stage_copies_only_from_stages_above_it(self):
        # A name BuildKit does not know yet is an image on Docker Hub to it.
        known, every = {'proj', 'reborn', 'downloads', 'dl', 'env', 'apks', 'rust-dist'}, set(stages())
        for word, rest in instructions():
            if word == 'FROM':
                known.add(rest.split()[-1])
            for name in re.findall(r'\bfrom=([\w-]+)', rest):
                self.assertIn(name, known, 'below' if name in every else 'unknown')

    def test_apt_reads_one_snapshot(self):
        apt = [run for run in runs() if 'apt-get' in run]
        self.assertEqual(len(apt), 2)
        self.assertRegex(apt[0], r'snapshot\.ubuntu\.com/ubuntu/\d{8}T\d{6}Z')
        # The tests' packages come on top, from the sources the first step left: a longer first
        # step would make every stage again.
        self.assertNotIn('sources.list', apt[1])
        self.assertEqual(stages()['test-base'][0], 'base')

    def test_network_is_off_in_every_step_but_apt(self):
        self.assertTrue(runs())
        for run in runs():
            if 'apt-get' not in run:
                self.assertIn('--network=none', run.split('\n')[0])

    def test_no_cache_mount_and_no_ccache(self):
        text = '\n'.join(rest for _, rest in instructions())
        self.assertNotIn('type=cache', text)
        self.assertNotIn('ccache', text.lower())

    def test_no_step_asks_git(self):
        call = re.compile(r'(^|[;&|({]|\$\()\s*(nice\s+)?git\s', re.M)
        self.assertFalse(call.findall('\n'.join(runs())))
        for script in (IMAGE / 'helpers').glob('*.sh'):
            self.assertFalse(call.findall(script.read_text()), script.name)
        self.assertNotIn('--mount=type=git', '\n'.join(runs()))

    def test_an_unanswered_git_query_fails_the_step(self):
        steps = [run for run in runs() if 'git-unknown' in run]
        # The third-party layers only print (layer.sh): FFmpeg and Mesa ask there. Later steps inherit
        # their list, so they empty it first and fail on what they ask themselves.
        self.assertEqual(len(steps), 1)
        for text in (steps[0], (IMAGE / 'helpers/branch.sh').read_text()):
            self.assertLess(text.index('\nrm -f /tmp/git-unknown\n'), text.index('\nbr() {'))
            with tempfile.TemporaryDirectory() as folder:
                asked = Path(folder) / 'git-unknown'
                block = re.search(r'^\[ ! -e /tmp/git-unknown \] \|\|\n.*$', text, re.M).group()
                block = 'set -eu\nname=x\n' + block.replace('/tmp/git-unknown', str(asked))
                self.assertEqual(subprocess.run(['sh', '-c', block + '\ntrue']).returncode, 0)
                asked.write_text('git what\n')
                self.assertNotEqual(subprocess.run(['sh', '-c', block + '\ntrue'],
                                                   capture_output=True).returncode, 0)

    def test_no_server_path_is_fixed(self):
        text = (IMAGE / 'Dockerfile').read_text()
        self.assertNotIn('/mnt/', text)
        self.assertNotIn('/home/', text.replace('/home/builder', ''))

    def test_commit_arguments_are_declared_no_earlier_than_needed(self):
        stage, where = None, {}
        for word, rest in instructions():
            if word == 'FROM':
                stage = rest.split()[-1]
            elif word == 'ARG':
                for name in rest.split():
                    where.setdefault(name.split('=')[0], set()).add(stage)
        self.assertEqual(where.get('GIT_COMMIT'), {'rootfs'})
        self.assertEqual(where.get('GIT_TIME'), {'rootfs'})
        self.assertEqual(where.get('GIT_DESCRIBE'), {'rootfs'})
        self.assertEqual(where.get('BUILD_ID'), {'rootfs'})
        self.assertEqual(where.get('REBORN_COMMIT'), {'reborn-build', 'rootfs'})
        self.assertEqual(where.get('PLATFORM_TREE'), {'platform', 'rootfs'})


def stages():
    """name -> (its FROM's base, [(word, rest)])."""
    out = {}
    for word, rest in instructions():
        if word == 'FROM':
            parts = rest.split()
            name = parts[-1]
            out[name] = (parts[0], [])
        elif out:
            out[name][1].append((word, rest))
    return out


def text_of(stage):
    return '\n'.join(f'{word} {rest}' for word, rest in stages()[stage][1])


class Remaining(unittest.TestCase):
    """The stages above the root: codecs, keys, image files, packaging."""

    def test_the_kernel_gives_its_files_by_their_paths(self):
        kernel = text_of('kernel')
        for name in ('arch/arm/boot/compressed/vmlinux', 'modules.order',
                     'include/config/kernel.release'):
            self.assertIn(name, kernel)
        self.assertNotIn("-exec cp {} /out/", kernel)

    def test_buildkit_is_given_no_key(self):
        text = (IMAGE / 'Dockerfile').read_text()
        self.assertNotIn('type=secret', text)
        self.assertNotIn('KEYS_LABEL', text)
        self.assertNotIn('keys', stages())
        for name in ('Y2_LASTFM_API_KEY', 'Y2_LASTFM_SHARED_SECRET', 'Y2_REPORT_UPLOAD_KEY'):
            self.assertNotIn(name, text)

    def test_images_package_and_output_come_from_the_root(self):
        self.assertIn('from=rootfs', text_of('images'))
        self.assertIn('--from=rootfs', text_of('package'))
        output = text_of('output')
        self.assertIn('--from=images', output)
        self.assertIn('buildroot/images/rootfs.tar', output)

    def test_the_packaging_image_is_small(self):
        # It is loaded into docker's image store: not the whole Buildroot tree.
        self.assertEqual(stages()['package'][0], 'base')
        copied = [rest for word, rest in stages()['package'][1]
                  if word == 'COPY' and '--from=rootfs' in rest]
        self.assertTrue(copied)
        for rest in copied:
            self.assertNotIn('per-package', rest)
            self.assertNotRegex(rest, r'buildroot/(build|host)/? ')
            # Half of what it was: they are in the output folder already, and the container is given
            # them from there. The root's step says what they are.
            self.assertNotIn('buildroot/images', rest)
        self.assertIn('$OUT/root-images.sha256', text_of('package'))
        self.assertIn('sha256sum rootfs.tar rootfs.ext2 > $OUT/root-images.sha256', text_of('rootfs'))

    def test_packaging_gets_what_puts_the_keys_in(self):
        package = text_of('package')
        for name in ('helpers/keyroot.py', 'helpers/key_files.py', 'helpers/templates'):
            self.assertIn(name, package)

    def test_the_stock_firmware_is_never_given_to_buildkit(self):
        text = (IMAGE / 'Dockerfile').read_text()
        self.assertNotIn('from=stock', text)

    LAYERS = ('layer-tools', 'layer-slow', 'layer-media', 'layer-system', 'layer-rest')

    def test_each_third_party_layer_is_given_its_own_part_only(self):
        spec = importlib.util.spec_from_file_location('layers', IMAGE / 'helpers/layers.py')
        layers = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(layers)
        self.assertEqual(len(self.LAYERS), len(layers.LAYERS) + 1)
        for number, (below, name) in enumerate(zip(('layer-base', *self.LAYERS), self.LAYERS)):
            text = text_of(name)
            self.assertEqual(stages()[name][0], below)
            self.assertEqual(set(re.findall(r'/tmp/plan/(\d+)/', text)), {str(number)})
            self.assertEqual(set(re.findall(r'from=([\w-]+)', text)), {'third-plan', 'third-archives'})
            self.assertIn(f'layer.sh {number}', text)
        self.assertEqual(stages()['third-party'][0], self.LAYERS[-1])

    def test_the_variant_leaves_the_third_party_stage_alone(self):
        for name in ('third-party', 'third-plan', 'br-source', 'apt', 'base', *self.LAYERS):
            self.assertNotIn('VARIANT', text_of(name))
        self.assertEqual(stages()['codecs'][0], 'third-party')
        for name in ('programs', 'branch', 'rootfs'):
            self.assertEqual(stages()[name][0], 'codecs')


class LaterQueries(unittest.TestCase):
    """The stages after BK4 must fail on their own unanswered git queries too."""

    def fails_only_with_a_query(self, script):
        with tempfile.TemporaryDirectory() as folder:
            asked = Path(folder) / 'git-unknown'
            script = 'set -eu\n' + script.replace('/tmp/git-unknown', str(asked))
            self.assertEqual(subprocess.run(['sh', '-c', script]).returncode, 0)
            asked.write_text('git what\n')
            self.assertNotEqual(subprocess.run(['sh', '-c', script],
                                               capture_output=True).returncode, 0)

    def helper(self, name):
        text = (IMAGE / 'helpers' / name).read_text()
        self.assertLess(text.index('\nrm -f /tmp/git-unknown\n'), text.index('\nbr() {'))
        block = re.search(r'^\[ ! -e /tmp/git-unknown \] \|\|\n.*$', text, re.M).group()
        self.fails_only_with_a_query(block + '\ntrue')

    def test_the_codec_stage(self):
        self.helper('codecs.sh')


class PublicCodecs(unittest.TestCase):
    def test_the_check_names_the_library_and_not_kconfigs_record_of_the_option(self):
        script = (IMAGE / 'helpers/codecs.sh').read_text()
        block = re.search(r'^if find .*\n(?:    .*\n)+fi$', script, re.M).group()
        record = 'build/buildroot-config/br2/package/libfreeaptx.h'
        library = 'per-package/bluez-alsa/target/usr/lib/libfreeaptx.so.0.2.2'
        source = 'build/libfreeaptx-0.2.2/Makefile'
        for names, fails in (((record,), False), ((record, library), True), ((source,), True)):
            with tempfile.TemporaryDirectory() as folder, self.subTest(names):
                (Path(folder) / 'per-package').mkdir()
                for name in names:
                    path = Path(folder) / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text('')
                done = subprocess.run(['sh', '-c', f'set -eu\nB={folder}\n{block}\n'],
                                      capture_output=True, text=True)
                self.assertEqual(done.returncode != 0, fails, done.stdout)


    MAKE = """#!/bin/sh
echo "$*" >> $T/calls
case "$*" in *' bluez-alsa printvars '*)
    cp $T/br/package/pkg-utils.mk $T/seen
    d=$T/out/buildroot/build/bluez-alsa-4; p=$T/out/buildroot/per-package/bluez-alsa
    mkdir -p $d $p/target/usr/bin $p/target/usr/lib $p/host
    echo licence > $d/COPYING; : > $d/.stamp_installed
    echo bluez-alsa,./usr/bin/bluealsa > $d/.files-list.txt
    echo own > $p/target/usr/bin/bluealsa; echo glib > $p/target/usr/lib/libglib.so
    echo "BLUEZ_ALSA_DIR=$d" ;;
esac
"""

    def public(self, top, line=LINKED):
        for name in ('br/package', 'bin', 'lib', 'out/logs', 'out/buildroot/build',
                     'out/buildroot/per-package/libglib2/target/usr/lib'):
            (top / name).mkdir(parents=True)
        (top / 'out/buildroot/.config').write_text('')
        (top / 'out/buildroot/per-package/libglib2/target/usr/lib/libglib.so').write_text('glib\n')
        (top / 'br/package/pkg-utils.mk').write_text(f'a\n{line}\n{FINAL}\n')
        (top / 'bin/make').write_text(self.MAKE)
        (top / 'bin/make').chmod(0o755)
        for name in ('rsync_guard.sh', 'carry.py'):
            shutil.copy(IMAGE / 'helpers' / name, top / 'lib')
        script = (IMAGE / 'helpers/codecs.sh').read_text().replace('/usr/local/lib/', f'{top}/lib/')
        return subprocess.run(['sh', '-c', script, 'codecs.sh', 'public'], capture_output=True, text=True,
                              env={'PATH': f'{top}/bin:/usr/bin:/bin', 'T': str(top), 'OUT': f'{top}/out',
                                   'BRSRC': f'{top}/br', 'PROJECT': str(top)})

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_the_layer_gets_only_bluez_alsas_own_files(self):
        with tempfile.TemporaryDirectory() as folder:
            top = Path(folder)
            done = self.public(top)
            self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
            self.assertIn(f'{TAB * 3}rsync -a \\\n', (top / 'seen').read_text())
            self.assertEqual((top / 'br/package/pkg-utils.mk').read_text(), f'a\n{LINKED}\n{FINAL}\n')
            package = top / 'out/buildroot/per-package/bluez-alsa'
            self.assertEqual([str(p.relative_to(package)) for p in package.rglob('*') if p.is_file()],
                             ['target/usr/bin/bluealsa'])
            self.assertTrue((package / 'host').is_dir())
            self.assertTrue((top / 'out/buildroot/build/bluez-alsa-4/COPYING').is_file())
            self.assertEqual(sorted(p.name for p in (top / 'out').iterdir()), ['buildroot', 'logs'])

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_another_line_of_buildroot_fails_the_public_codecs(self):
        with tempfile.TemporaryDirectory() as folder:
            done = self.public(Path(folder), LINKED.replace('rsync -a', 'rsync -aX'))
            self.assertNotEqual(done.returncode, 0)
            self.assertIn('not the expected one', done.stderr)


class Variant(unittest.TestCase):
    """The public codec set: the defconfigs cfg.py writes."""

    OFF = '# BR2_PACKAGE_Y2_CODEC_APTX is not set'

    def configs(self, mode, variant):
        with tempfile.TemporaryDirectory() as folder:
            src, dst = Path(folder) / 'in', Path(folder) / 'out'
            src.mkdir()
            (src / 'Config.in').write_text('')
            (src / 'y2_production_defconfig').write_text(
                'BR2_arm=y\nBR2_JLEVEL=0\nBR2_PACKAGE_Y2_CODEC_EXPERIMENTS=y\n')
            subprocess.run([sys.executable, str(IMAGE / 'helpers/cfg.py'), mode, str(src),
                            str(dst), variant], check=True)
            return (dst / 'y2_production_defconfig').read_text().splitlines()

    def test_public_turns_aptx_off_above_the_third_party_stage(self):
        for mode in ('codecs', 'full', 'small', 'tailscale', 'fonts', 'platform', 'reborn'):
            with self.subTest(mode):
                self.assertIn(self.OFF, self.configs(mode, 'public'))
                self.assertNotIn(self.OFF, self.configs(mode, 'private'))
        self.assertNotIn(self.OFF, self.configs('third', 'public'))

    def test_the_root_keeps_the_commits_job_level_in_its_configuration(self):
        for mode, level in (('full', 'BR2_JLEVEL=0'), ('third', 'BR2_JLEVEL=3')):
            found = [line for line in self.configs(mode, 'private') if 'JLEVEL' in line]
            self.assertEqual(found, [level], mode)


class Comments(unittest.TestCase):
    """A stage's key is its configuration: only what Kconfig reads may be in it."""

    BASE = 'BR2_arm=y\n# A note.\n\n# BR2_PACKAGE_X is not set\nBR2_PACKAGE_ZLIB=y\n'
    MENU = 'source "$BR2_EXTERNAL_Y2LINUX_PATH/package/libldac/Config.in"\n'
    OURS = ('\n# Our own program, off until asked for.\nBR2_PACKAGE_Y2_MTP=y\n',
            '\n# Its menu.\nsource "$BR2_EXTERNAL_Y2LINUX_PATH/package/y2-mtp/Config.in"\n')

    def written(self, mode, config, menu):
        with tempfile.TemporaryDirectory() as folder:
            src, dst = Path(folder) / 'in', Path(folder) / 'out'
            src.mkdir()
            (src / 'Config.in').write_text(menu)
            (src / 'y2_production_defconfig').write_text(config)
            subprocess.run([sys.executable, str(IMAGE / 'helpers/cfg.py'), mode, str(src),
                            str(dst), 'private'], check=True)
            return ((dst / 'y2_production_defconfig').read_text(),
                    (dst / 'Config.in').read_text() if (dst / 'Config.in').exists() else '')

    def test_our_package_with_its_comment_changes_no_third_party_input(self):
        for mode in ('third', 'codecs'):
            with self.subTest(mode):
                self.assertEqual(self.written(mode, self.BASE, self.MENU),
                                 self.written(mode, self.BASE + self.OURS[0], self.MENU + self.OURS[1]))

    def test_a_comment_reaches_no_stage_and_the_options_keep_their_order(self):
        for mode in ('full', 'third', 'codecs', 'small', 'tailscale', 'fonts', 'platform', 'reborn'):
            with self.subTest(mode):
                config, menu = self.written(mode, self.BASE, '# A menu.\n\n' + self.MENU)
                self.assertEqual(config.splitlines()[:3],
                                 ['BR2_arm=y', '# BR2_PACKAGE_X is not set', 'BR2_PACKAGE_ZLIB=y'])
                self.assertIn(menu, ('', self.MENU))


class Batches(unittest.TestCase):
    """Our packages, in batches by how often they change: each is built in one, from its own files."""
    REPO = IMAGE.parents[1]
    PLACES = {'small': 'small', 'tailscale': 'tailscale', 'fonts': 'fonts', 'platform': 'platform',
              'reborn-build': 'reborn'}

    def built(self, stage, mode):
        text = text_of(stage).replace('\\\n', ' ')
        return re.search(rf'branch\.sh {mode} ([^\n]*)', text)[1].split()

    def ours(self, mode):
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / 'in'
            src.mkdir()
            for path in ('Config.in', 'configs/y2_production_defconfig'):
                shutil.copy(self.REPO / 'buildroot' / path, src)
            subprocess.run([sys.executable, str(IMAGE / 'helpers/cfg.py'), mode, str(src),
                            str(Path(tmp) / 'out'), 'private'], check=True)
            config = (Path(tmp) / 'out/y2_production_defconfig').read_text()
            menu = (Path(tmp) / 'out/Config.in')
            known = re.findall(r'package/(reborn|y2-[\w-]+)/', menu.read_text()) if menu.exists() else []
        on = {name.lower().replace('_', '-')
              for name in re.findall(r'^BR2_PACKAGE_(REBORN|Y2_\w+)=y', config, re.M)}
        return on & {path.parent.name for path in self.REPO.glob('buildroot/package/*/*.mk')}, set(known)

    def test_each_of_our_packages_is_built_in_one_batch(self):
        everything = sorted(name for stage, mode in self.PLACES.items()
                            for name in self.built(stage, mode))
        self.assertEqual(everything, sorted(self.ours('full')[0] - {'libfreeaptx', 'libldac'}))

    def test_a_batch_is_configured_for_its_packages_alone(self):
        for stage, mode in self.PLACES.items():
            with self.subTest(stage):
                on, known = self.ours(mode)
                self.assertEqual(on, set(self.built(stage, mode)))
                self.assertEqual(known - {'y2-codec-experiments'}, on)

    def test_a_batch_takes_the_files_of_its_packages_alone(self):
        for stage in ('small', 'tailscale', 'fonts'):
            with self.subTest(stage):
                taken = [part for word, rest in stages()[stage][1] if word == 'COPY'
                         and re.search('--from=(proj|dl) ', rest)
                         for part in rest.split()[:-1] if not part.startswith('--')]
                names = {re.sub('.*/', '', part) for part in taken if re.search('(^|/)y2-', part)}
                for name in names:
                    self.assertTrue(fnmatch.filter(self.built(stage, stage), name), name)
                others = [part for part in taken if part.startswith(('tools/', 'kernel/'))]
                self.assertEqual(bool(others), stage == 'small', others)
        for stage in ('tailscale', 'fonts'):
            self.assertNotIn('small', text_of(stage))
        # A change of Tailscale leaves this file as it was, and the fonts' step with it.
        self.assertIn('COPY --from=tailscale /tmp/wanted ', text_of('fonts'))
        self.assertEqual(text_of('fonts').count('--from=tailscale'), 1)

    def test_the_root_and_the_output_take_every_batch(self):
        for stage in self.PLACES:
            self.assertIn(f'COPY --chown=1000:1000 --from={stage} $OUT/carry/buildroot/ $OUT/buildroot/',
                          text_of('rootfs'))
            self.assertIn(f'COPY --link --from={stage} $WORK/Y2Linux/out/$NAME/carry/logs /logs',
                          (IMAGE / 'Dockerfile').read_text())


class Inputs(unittest.TestCase):
    def sources(self):
        out = []
        for word, rest in instructions():
            parts = rest.split()
            if word == 'COPY' and '--from=proj' in parts:
                out += [part for part in parts if not part.startswith('--')][:-1]
            out += re.findall(r'from=proj,source=([^,\s]+)', rest)
        return out

    def test_every_copy_from_the_project_is_listed(self):
        self.assertTrue(self.sources())
        for source in self.sources():
            self.assertTrue(contexts.listed(source), source)

    def test_the_device_trees_get_every_header_they_name_by_path(self):
        dts = IMAGE.parents[1] / 'kernel/dts'
        named = sorted({name for path in dts.glob('*.dts')
                        for name in re.findall(r'#include "/project/([^"]+)"', path.read_text())})
        self.assertTrue(named)
        taken = [part for word, rest in stages()['images'][1] if word == 'COPY'
                 for part in rest.split()]
        for name in named:
            self.assertTrue(any(name == part or name.startswith(part + '/') for part in taken),
                            name)

    def test_packaging_gets_every_module_it_imports(self):
        root = IMAGE.parents[1]
        seen, todo = set(), ['tools/production/package.py', 'tools/production/validate.py']
        while todo:
            name = todo.pop()
            if name in seen:
                continue
            seen.add(name)
            for node in ast.walk(ast.parse((root / name).read_text())):
                modules = [a.name for a in node.names] if isinstance(node, ast.Import) else []
                if isinstance(node, ast.ImportFrom) and node.module:
                    modules = [node.module] + [f'{node.module}.{a.name}' for a in node.names]
                for module in modules:
                    path = module.replace('.', '/') + '.py'
                    if module.startswith('tools.') and (root / path).is_file():
                        todo.append(path)
        taken = [part for word, rest in stages()['package'][1]
                 if word == 'COPY' and '--from=proj' in rest for part in rest.split()]
        for name in sorted(seen):
            self.assertTrue(any(name == part or name.startswith(part + '/') for part in taken),
                            name)

    def given(self, stage):
        """What a stage has of the project: its own copies, its base's and those of a stage it copies the project of."""
        base, steps = stages().get(stage, (None, []))
        out = self.given(base) if base else set()
        for word, rest in steps:
            parts = [part for part in rest.split() if not part.startswith('--')]
            source = re.search(r'--from=([\w-]+)', rest)
            if word == 'COPY' and source and source[1] == 'proj':
                out |= {part.rstrip('/') for part in parts[:-1]}
            elif word == 'COPY' and source and parts[0] == '$PROJECT/':
                out |= self.given(source[1])
        return out

    def test_every_copied_script_has_the_files_beside_it_that_it_reads(self):
        root, missing, read = IMAGE.parents[1], [], set()
        for stage in stages():
            given = self.given(stage)
            for name in sorted(part for part in given if part.endswith('.py') and (root / part).is_file()):
                text = (root / name).read_text()
                wanted = {str(Path(name).parent / file) for file in re.findall(
                    r"""__file__\)(?:\.resolve\(\))?(?:\.with_name\(|\.parent ?/ ?)['"]([^'"]+)['"]""", text)}
                for node in ast.parse(text).body:
                    if isinstance(node, ast.ImportFrom) and node.module and node.module.startswith('tools.'):
                        modules = [node.module] + [f'{node.module}.{a.name}' for a in node.names]
                        wanted |= {path for path in (m.replace('.', '/') + '.py' for m in modules)
                                   if (root / path).is_file()}
                read |= wanted
                missing += [f'{stage}: {name} reads {file}' for file in sorted(wanted)
                            if not any(file == part or file.startswith(part + '/')
                                       or fnmatch.fnmatch(file, part) for part in given)]
        self.assertIn('tools/production/ffmpeg9.py', read)
        self.assertEqual(missing, [])

    def test_the_platforms_tests_get_every_test_file_they_import(self):
        root = IMAGE.parents[1]
        taken = [part for word, rest in stages()['platform-test'][1]
                 if word == 'COPY' and '--from=proj' in rest for part in rest.split()]
        given = [root / part for part in taken if part.startswith('tests/')]
        files = [path for top in given for path in ([top] if top.is_file() else top.rglob('*.py'))]
        self.assertGreater(len(files), len(given))
        for path in files:
            for node in ast.walk(ast.parse(path.read_text()) if path.suffix == '.py' else ast.Pass()):
                names = [a.name for a in node.names] if isinstance(node, ast.Import) else []
                if isinstance(node, ast.ImportFrom) and node.module and not node.level:
                    names = [node.module]
                for name in names:
                    file = root / 'tests' / (name.split('.')[0] + '.py')
                    if file.is_file():
                        self.assertIn(file, files, f'{path.name} imports it')

    def test_packaging_has_a_reborn_folder_for_the_source_notice(self):
        self.assertTrue(any(word == 'RUN' and 'install -d $REBORN' in rest
                            for word, rest in stages()['package'][1]))

    def test_packaging_gets_every_file_package_py_copies(self):
        script = (IMAGE.parents[1] / 'tools/production/package.py').read_text()
        named = set(re.findall(r"""'((?:docs|tools|tests|buildroot/inputs)[^'\s]*)'""", script))
        self.assertIn('tools/build/inputs.lock.json', named)
        taken = [part.rstrip('/') for word, rest in stages()['package'][1]
                 if word == 'COPY' and '--from=proj' in rest for part in rest.split()]
        for name in sorted(named):
            self.assertTrue(any(name == part or name.startswith(part + '/') for part in taken),
                            name)

    def test_every_listed_project_input_is_taken(self):
        for path, stages in contexts.PROJECT:
            if stages == 'arguments':
                continue
            taken = any(source == path or source.startswith(path + '/')
                        or fnmatch.fnmatch(path, source) for source in self.sources())
            self.assertTrue(taken, path)


class Guards(unittest.TestCase):
    def guard(self, mode, text):
        with tempfile.TemporaryDirectory() as folder:
            makefile = Path(folder) / 'pkg-utils.mk'
            makefile.write_text(text)
            done = subprocess.run(['sh', str(IMAGE / 'helpers/rsync_guard.sh'), mode, makefile],
                                  capture_output=True, text=True)
            return done.returncode, makefile.read_text()

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_branches_copy_instead_of_linking(self):
        code, text = self.guard('branch', f'a\n{LINKED}\n{FINAL}\n')
        self.assertEqual((code, text), (0, f'a\n{TAB * 3}rsync -a \\\n{FINAL}\n'))

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_root_copies_without_hard_links(self):
        code, text = self.guard('root', f'{LINKED}\n{FINAL}\n')
        self.assertEqual((code, text),
                         (0, f'{LINKED}\n{FINAL.replace(" --hard-links", "")}\n'))

    @unittest.skipUnless(shutil.which('sh'), 'needs sh')
    def test_another_buildroot_line_fails_the_build(self):
        for mode, line in (('branch', LINKED), ('root', FINAL)):
            with self.subTest(mode):
                changed = line.replace('rsync -a', 'rsync -aX') + '\n'
                code, text = self.guard(mode, changed)
                self.assertNotEqual(code, 0)
                self.assertEqual(text, changed)

    def test_both_workarounds_are_in_the_build(self):
        self.assertIn('rsync_guard.sh root', '\n'.join(runs()))
        self.assertIn('rsync_guard.sh branch', (IMAGE / 'helpers/branch.sh').read_text())
