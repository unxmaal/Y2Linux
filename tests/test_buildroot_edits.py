import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools.production import modernize_buildroot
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

    def test_the_exfat_checker_compares_whole_names(self):
        # Before 1.4.5 fsck.exfat could take a name for a longer one that begins with it (exfatprogs issue 397).
        edits = next(row[1] for row in BUMPS if row[0] == "exfatprogs")
        version = edits[0][1].split(" = ")[1]
        self.assertGreaterEqual(tuple(map(int, version.split("."))), (1, 4, 5))

    def test_every_patch_in_the_repository_reaches_the_build(self):
        # BlueZ's lay there unused: apply() went by a list of names, and nothing failed (y2r-3d0q).
        ours = Path(modernize_buildroot.__file__).resolve().parents[2] / "buildroot/patches"
        steps = ("bump", "bump_pypi", "replace_once", "fdk_aac_free", "bluez_alsa", "ca_certificates",
                 "bootlin_toolchain")
        with tempfile.TemporaryDirectory() as d:
            for folder in [*ours.iterdir(), Path("dropped")]:
                Path(d, "package", folder.name).mkdir(parents=True)
            for name in ("bluez5_utils/0009-y2-old.patch", "dropped/0001-y2-old.patch", "dropped/0001-theirs.patch"):
                Path(d, "package", name).write_text("")
            with mock.patch.multiple(modernize_buildroot, **{step: mock.DEFAULT for step in steps}):
                modernize_buildroot.apply(Path(d))
            there = {str(p.relative_to(Path(d, "package"))): p.read_bytes() for p in Path(d).rglob("*.patch")}
        wanted = {str(p.relative_to(ours)): p.read_bytes() for p in ours.rglob("*.patch")}
        self.assertGreater(len(wanted), 10)
        self.assertEqual(there.pop("dropped/0001-theirs.patch"), b"")
        self.assertEqual(there, wanted)


if __name__ == "__main__":
    unittest.main()
