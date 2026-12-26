"""The player's user and groups, in Buildroot's users-table form."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
MOGRIX = 990


def users_tables():
    """Every _USERS variable under buildroot/, as rows of fields."""
    tables = {}
    for path in sorted((ROOT/'buildroot').rglob('*.mk')):
        text = path.read_text().replace('\\\n', ' ')
        found = re.findall(r'^[ \t]*define[ \t]+(\w+_USERS)\b[^\n]*\n(.*?)^[ \t]*endef', text, re.M | re.S)
        found += re.findall(r'^[ \t]*(\w+_USERS)[ \t]*[:+?]?=([^\n]*)', text, re.M)
        for name, body in found:
            lines = (line.split('#')[0].split() for line in body.splitlines())
            tables.setdefault(name, []).extend(line for line in lines if line)
    return tables


class PlayerUser(unittest.TestCase):
    def player(self):
        tables = users_tables()
        self.assertIn('REBORN_USERS', tables, 'REBORN_USERS is not defined')
        return tables['REBORN_USERS']

    def test_the_player_has_a_fixed_user_and_groups(self):
        self.assertEqual(sorted(row[:4] + row[7:8] for row in self.player()), [
            ['-', '-', 'input', '992', '-'],
            ['-', '-', 'render', '993', '-'],
            ['reborn', '991', 'reborn', '991', 'input,render,video,audio'],
        ])

    def test_no_number_is_used_twice(self):
        self.player()
        users, groups = {MOGRIX: {'mogrix'}}, {MOGRIX: {'mogrix'}}
        for rows in users_tables().values():
            for user, uid, group, gid, *_ in rows:
                if user != '-' and int(uid) >= 0:
                    users.setdefault(int(uid), set()).add(user)
                if int(gid) >= 0:
                    groups.setdefault(int(gid), set()).add(group)
        for numbers in (users, groups):
            self.assertEqual({number: names for number, names in numbers.items() if len(names) > 1}, {})

    def test_the_user_cannot_log_in(self):
        rows = [row for row in self.player() if row[0] == 'reborn']
        self.assertEqual([row[4:7] for row in rows], [['*', '-', '-']])


if __name__ == '__main__':
    unittest.main()
