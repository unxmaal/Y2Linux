"""One program reads upstream's releases and a fork's: signed apart, a release has upstream's form."""
# SPDX-License-Identifier: GPL-2.0-only
import contextlib
import io
import json
import re
import shutil
import tarfile
from unittest import mock
import unittest
import zipfile

from tests.release_fixture import KEY_ID, VERSIONS, ReleaseCase, names
from tools.production import release
from tools.update import package

NOW = 1790000000
WITHDRAWN = [{'sequence': 500, 'release_version': '1.0.0-beta.3', 'reason': 'bad'}]
SERVED = {'schema': 'org.y2linux.release-index/v1', 'product': 'Y2', 'key_id': KEY_ID, 'serial': NOW + 7,
          'latest': {'tag': 'baseline-6', 'release_version': '1.0.0-beta.4', 'sequence': 600,
                     'manifest_sha256': '0' * 64}, 'withdrawn': WITHDRAWN}

# The form of upstream's e22623f8, written out. In canonical JSON the order is the alphabet's.
PAYLOAD = {'bytes': int, 'encoding': str, 'name': str, 'raw_bytes': int, 'raw_sha256': str, 'sha256': str}
MANIFEST = {
    'allow_downgrade': bool, 'data_schema': int, 'hardware_revision': str, 'kernel': str, 'key_id': str,
    'layout_schema': int, 'minimum_sequence': int, 'notes': str,
    'payloads': {'bootimg': PAYLOAD, 'recovery': PAYLOAD,
                 'rootfs': {'bytes': int, 'encoding': str, 'name': str, 'raw_bytes': int, 'raw_crc32': int,
                            'raw_sha256': str, 'segment_bytes': int, 'segments': [int], 'sha256': str}},
    'product': str, 'reborn_commit': str, 'reborn_database_schema': int, 'reborn_version': str,
    'recovery_api': int, 'release_version': str, 'rollback_allowed': bool, 'rootfs_contract': str,
    'rootfs_version': str, 'schema': int, 'sequence': int, 'signature_format': str, 'y2linux_commit': str}
INDEX = {
    'key_id': str, 'latest': {'manifest_sha256': str, 'release_version': str, 'sequence': int, 'tag': str},
    'product': str, 'schema': str, 'serial': int,
    'withdrawn': [{'reason': str, 'release_version': str, 'sequence': int}]}


def form(value):
    if isinstance(value, dict):
        return {key: form(item) for key, item in value.items()}
    if isinstance(value, list):
        kinds = [form(item) for item in value]
        return kinds[:1] if all(kind == kinds[0] for kind in kinds) else kinds
    return type(value)


def order(value):
    """The keys in the order of the file."""
    if isinstance(value, dict):
        return [(key, order(item)) for key, item in value.items()]
    return order(value[0]) if isinstance(value, list) and value else None


class Form(ReleaseCase):
    def upstreams_way(self, notes):
        """What `release.py build` and `publish` of e22623f8 did from the finished packages to the
        upload, copied from there; only names of folders and of the key are this test's."""
        folder, first = self.workspace, self.out / 'release-7/first-install'
        made = self.root / 'upstream'
        made.mkdir()
        ota, assets, versions = made / 'ota', made / 'assets', VERSIONS
        version = versions['release_version']
        with mock.patch('sys.argv', ['package.py', 'candidate', str(self.out / 'release-7/update'), '--output',
                                     str(ota), '--private', str(self.key), '--key-id', KEY_ID,
                                     '--rollback-allowed', '--notes', notes]), \
                contextlib.redirect_stdout(io.StringIO()):
            package.main()
        assets.mkdir()
        for path in ota.iterdir():
            shutil.copy2(path, assets / path.name)
        name = f'Y2Linux-{version}-first-install'
        staging = made / name
        shutil.copytree(first, staging)
        self.zip(['zip', '-q', '-r', '-6', assets / f'{name}.zip', name], cwd=made)
        legal_info = folder / 'buildroot/legal-info'
        epoch = 1700000000
        own = sorted(path.name for path in (legal_info / 'sources').iterdir()
                     if path.name.startswith(('y2-', 'reborn')))
        third = made / 'third-party.tar'
        release.deterministic_tar(third, legal_info, [
            f'sources/{path.name}' for path in (legal_info / 'sources').iterdir()
            if path.name not in own] + ['host-sources'], epoch)
        third_name = f'Y2Linux-sources-third-party-{release.sha256(third)[:12]}.tar'
        third.rename(assets / third_name)
        note = legal_info / 'THIRD-PARTY-SOURCES.txt'
        note.write_text(f'The package sources listed in manifest.csv and host-manifest.csv, except this project\'s own '
                        f'packages (sources/{", sources/".join(own)}), are in {third_name} '
                        f'(SHA-256 {release.sha256(assets / third_name)}), attached to this release.\n')
        toolchain = self.toolchain
        shutil.copy2(toolchain, assets / toolchain.name)
        with note.open('a') as stream:
            stream.write(f'glibc and the GCC runtime libraries come from the prebuilt Bootlin toolchain; their sources '
                         f'are in {toolchain.name} (SHA-256 {release.sha256(toolchain)}), attached to this release.\n')
        release.deterministic_tar(
            assets / f'Y2Linux-{version}-sources-buildroot-legal-info.tar', legal_info,
            [path.name for path in legal_info.iterdir() if path.name not in ('sources', 'host-sources')]
            + [f'sources/{name}' for name in own], epoch)
        linux = self.project / '.cache/downloads' / f"linux-{versions['kernel_version'].split('-', 1)[0]}.tar.xz"
        shutil.copy2(linux, assets / linux.name)
        sums = ''.join(f'{release.sha256(path)}  {path.name}\n' for path in sorted(assets.iterdir())
                       if path.name != 'SHA256SUMS')
        (assets / 'SHA256SUMS').write_text(sums)
        # publish
        latest = package.index_entry('baseline-7', (assets / 'manifest.json').read_bytes())
        serial = NOW
        if SERVED['serial'] >= serial:
            serial = SERVED['serial'] + 1
        package.release_index(assets, latest, self.key, KEY_ID, serial, SERVED.get('withdrawn', []))
        return assets

    def setUp(self):
        super().setUp()
        self.build()
        served = self.root / 'served.json'
        served.write_text(json.dumps(SERVED))
        with mock.patch.object(release.time, 'time', lambda: float(NOW)):
            self.sign('--notes', 'Some notes', index=('--previous-index', served))
        self.split, self.upstream = self.out / 'release-7/assets', self.upstreams_way('Some notes')

    def test_the_same_files_with_the_same_bytes(self):
        self.assertEqual(names(self.split), names(self.upstream))
        archive = f'Y2Linux-{VERSIONS["release_version"]}-first-install.zip'
        for name in names(self.upstream):
            one, other = (folder / name for folder in (self.split, self.upstream))
            if name == archive:  # zip notes when a file was read
                with zipfile.ZipFile(one) as a, zipfile.ZipFile(other) as b:
                    self.assertEqual({i.filename: (i.CRC, i.external_attr, i.compress_type) for i in a.infolist()},
                                     {i.filename: (i.CRC, i.external_attr, i.compress_type) for i in b.infolist()})
            elif name == 'SHA256SUMS':
                bare = [re.sub(rf'^\w+(?=  {re.escape(archive)}$)', '', folder.read_text(), flags=re.M)
                        for folder in (one, other)]
                self.assertEqual(*bare)
            else:
                self.assertEqual(one.read_bytes(), other.read_bytes(), name)

    def test_the_sums_leave_out_the_index_and_themselves(self):
        listed = [line.split('  ', 1)[1] for line in (self.split / 'SHA256SUMS').read_text().splitlines()]
        self.assertEqual(listed, sorted(listed))
        self.assertEqual(sorted([*listed, 'SHA256SUMS', 'releases.json', 'releases.sig']), names(self.split))

    def test_manifest_and_index_have_upstreams_keys_types_and_order(self):
        for name, wanted in (('manifest', MANIFEST), ('releases', INDEX)):
            with self.subTest(name):
                raw = (self.split / f'{name}.json').read_bytes()
                value = json.loads(raw)
                self.assertEqual(form(value), wanted)
                self.assertEqual(order(value), order(wanted))
                self.assertEqual(raw, package.canonical(value))
                self.assertEqual((self.split / f'{name}.sig').stat().st_size, 64)

    def test_nothing_of_the_split_is_in_the_archives(self):
        for path in self.split.glob('*.tar'):
            if path.name != self.toolchain.name:
                with tarfile.open(path) as archive:
                    self.assertFalse([n for n in archive.getnames() if not n.startswith('legal-info')])


if __name__ == '__main__':
    unittest.main()
