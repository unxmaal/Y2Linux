"""What the image's Dockerfile must keep to, read as text, and its two rsync workarounds."""
import fnmatch
from pathlib import Path
import re
import shutil
import subprocess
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

    def test_apt_reads_one_snapshot(self):
        apt = [run for run in runs() if 'apt-get' in run]
        self.assertEqual(len(apt), 1)
        self.assertRegex(apt[0], r'snapshot\.ubuntu\.com/ubuntu/\d{8}T\d{6}Z')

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
        # The third-party step only prints: FFmpeg and Mesa ask there. Later steps inherit its list,
        # so they empty it first and fail on what they ask themselves.
        self.assertEqual(len(steps), 2)
        for text in (steps[1], (IMAGE / 'helpers/branch.sh').read_text()):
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
