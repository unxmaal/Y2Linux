import tempfile
import unittest
from pathlib import Path

from tools.production.modernize_buildroot import BUMPS, bump


class BuildrootEdits(unittest.TestCase):
    def test_a_second_run_changes_nothing(self):
        for row in BUMPS:
            name, edits, old_archive = row[:3]
            with self.subTest(package=name), tempfile.TemporaryDirectory() as d:
                package = Path(d, "package", name)
                package.mkdir(parents=True)
                recipe, hashes = package / f"{name}.mk", package / f"{name}.hash"
                recipe.write_text("".join(f"{old}\n" for old, _ in edits))
                hashes.write_text(f"sha256  0  {old_archive}\n")
                bump(Path(d), *row)
                once = recipe.read_text(), hashes.read_text()
                self.assertEqual(once[0], "".join(f"{new}\n" for _, new in edits))
                bump(Path(d), *row)
                self.assertEqual((recipe.read_text(), hashes.read_text()), once)


if __name__ == "__main__":
    unittest.main()
