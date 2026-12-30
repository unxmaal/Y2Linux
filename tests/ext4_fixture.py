"""An ext4 image with a few files, made without mkfs: enough for tools/update/parts.py to read."""
# SPDX-License-Identifier: GPL-2.0-only
import struct

BLOCK = 4096


def ext4(raw, files=()):
    """Put a filesystem into the first MiB of raw. files: {path: content}, each below one block."""
    tree = {'': {}}
    for path, body in dict(files).items():
        at = ''
        for name in path.split('/')[:-1]:
            tree[at].setdefault(name, f'{at}/{name}')
            tree.setdefault(f'{at}/{name}', {})
            at = f'{at}/{name}'
        tree[at][path.split('/')[-1]] = body
    numbers = {'': 2, **{at: 11 + n for n, at in enumerate(name for name in tree if name)}}
    fresh = [max(numbers.values()) + 1, 40]  # the next inode and block

    def store(number, mode, data):
        block, fresh[1] = fresh[1], fresh[1] + 1
        raw[block * BLOCK:block * BLOCK + len(data)] = data
        inode = bytearray(256)
        struct.pack_into('<H2xI', inode, 0, mode, len(data))
        struct.pack_into('<4H4xIHHI', inode, 40, 0xf30a, 1, 4, 0, 0, 1, 0, block)
        offset = 2 * BLOCK + (number - 1) * 256
        raw[offset:offset + 256] = inode
    for at, entries in tree.items():
        rows = []
        for name, body in entries.items():
            if isinstance(body, str):
                number = numbers[body]
            else:
                number, fresh[0] = fresh[0], fresh[0] + 1
                store(number, 0o100644, body)
            length = 8 + len(name) + -len(name) % 4
            rows.append((struct.pack('<IHBB', number, length, len(name), 0) + name.encode()).ljust(length, b'\0'))
        store(numbers[at], 0o040755, b''.join(rows))
    struct.pack_into('<6I', raw, 1024 + 20, 0, 2, 2, 32768, 32768, 512)
    struct.pack_into('<H', raw, 1024 + 56, 0xef53)
    struct.pack_into('<I8xH6xI', raw, 1024 + 76, 1, 256, 0x40)
    struct.pack_into('<I', raw, BLOCK + 8, 2)
    return raw
