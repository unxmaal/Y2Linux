"""The CI step that finds the other half of a pair (.github/workflows/ci.yml), run with a made-up gh."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import textwrap
import unittest

CI = Path(__file__).resolve().parents[1] / '.github/workflows/ci.yml'
JQ = 'select(.state == "open" and .head.repo.full_name == .base.repo.full_name) | .number'


def steps():
    parts = CI.read_text().split('      - name: The other half of a pair\n')[1:]
    return [textwrap.dedent(part.split('        run: |\n', 1)[1].split('      - uses:', 1)[0]) for part in parts]


@unittest.skipUnless(shutil.which('bash'), 'needs bash, as the CI has')
class CiPair(unittest.TestCase):
    def ref(self, text, own='true', answer='92', fails=0):
        with tempfile.TemporaryDirectory() as folder:
            gh, out, asked = (Path(folder, name) for name in ('gh', 'out', 'asked'))
            gh.write_text(f'#!/bin/sh\nprintf "%s\\n" "$@" > {asked}\n[ {fails} = 0 ] || exit {fails}\necho {answer}\n')
            gh.chmod(0o755)
            done = subprocess.run(['bash', '-e', '-c', steps()[0]], capture_output=True, text=True, env={
                'PATH': f'{folder}:{os.environ["PATH"]}', 'OTHER': 'me/Y2Reborn', 'OWN': own, 'TEXT': text,
                'GITHUB_OUTPUT': str(out)})
            self.asked = asked.read_text().splitlines() if asked.exists() else None
            return out.read_text().strip() if done.returncode == 0 else None

    def test_both_jobs_look_the_same_way_and_use_the_answer(self):
        first, second = steps()
        self.assertEqual(first, second)
        self.assertEqual(CI.read_text().count('steps.pair.outputs.ref'), 4)

    def test_the_named_open_pull_request_is_the_other_half(self):
        self.assertEqual(self.ref('Merges.\r\n\r\nPair: 92\r\n'), 'ref=refs/pull/92/merge')
        self.assertEqual(self.asked, ['api', 'repos/me/Y2Reborn/pulls/92', '--jq', JQ])

    def test_without_an_open_pair_it_is_main(self):
        self.assertEqual(self.ref('Merges. Pair: the branch x\nPair: 92; rm x'), 'ref=main')
        self.assertIsNone(self.asked)
        self.assertEqual(self.ref('Pair: 92', answer=''), 'ref=main')

    def test_a_pull_request_from_elsewhere_names_no_pair(self):
        self.assertEqual(self.ref('Pair: 92', own='false'), 'ref=main')
        self.assertIsNone(self.asked)

    def test_no_answer_from_github_fails_the_run(self):
        self.assertIsNone(self.ref('Pair: 92', fails=1))


if __name__ == '__main__':
    unittest.main()
