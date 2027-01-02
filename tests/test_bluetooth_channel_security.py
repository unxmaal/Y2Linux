"""A Bluetooth channel stays open only on a link as secure as it needs: each check fails on the kernel's own lines
and passes on ours."""
from pathlib import Path
import json
import subprocess
import unittest

from test_power import run_c

PATCHES = Path(__file__).resolve().parents[1] / 'kernel/patches'
CORE, SOCK, ACCEPT, KEY = ('0079-bluetooth-channel-keeps-its-security.patch', '0080-bluetooth-socket-security-levels.patch',
                           '0076-bluetooth-offer-deferred-when-secure.patch', '0077-bluetooth-short-key-ends-the-link.patch')


def sides(name, marker):
    """The kernel's lines and ours of the hunk with `marker`, the unchanged ones in both."""
    hunks = (PATCHES / name).read_text().split('\n@@ ')[1:]
    [hunk] = [h.splitlines()[1:] for h in hunks if marker in h]
    return ['\n'.join(line[1:] for line in hunk if line[:1] in (' ', '', sign)) for sign in '-+']


HEAD = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
enum { BT_CONNECTED = 1, BT_CONNECT2 = 6, BT_CONNECT = 5, BT_CONFIG = 7 };
enum { BT_SECURITY_LOW = 1, BT_SECURITY_MEDIUM, BT_SECURITY_HIGH };
enum { HCI_CONN_ENCRYPT, FLAG_DEL, FLAG_DEFER_SETUP, BT_SK_DEFER_SETUP };
#define test_bit(bit, word) (*(word) >> (bit) & 1)
'''

LOOP = HEAD + r'''
#define BT_DBG(...)
#define ECONNREFUSED 111
#define HCI_ERROR_AUTH_FAILURE 5
#define L2CAP_DISC_TIMEOUT 1
enum { L2CAP_CHAN_CONN_ORIENTED = 3, L2CAP_MODE_LE_FLOWCTL = 0x80 };
#define list_for_each_entry(p, h, m) for (p = (h); p; p = NULL)
#define list_for_each_entry_safe(p, n, h, m) for (p = (h), n = NULL; p; p = n)
#define mutex_lock(l)
#define l2cap_chan_lock(c)
#define l2cap_chan_unlock(c)
#define l2cap_chan_hold(c)
#define l2cap_chan_put(c)
#define __l2cap_no_conn_pending(c) true
#define l2cap_check_enc_key_size(h, c) true
#define __set_chan_timer(c, t) ((void) 0)
#define hci_disconnect(h, r) ((void) 0)
struct l2cap_chan;
struct ops { void (*resume)(struct l2cap_chan *), (*close)(struct l2cap_chan *); };
struct l2cap_chan { int state, sec_level, min_sec_level, chan_type, mode; unsigned long flags; const struct ops *ops; };
struct hci_conn { unsigned long flags; int sec_level; };
static int resumed, closed, started;
static void resume(struct l2cap_chan *c) { resumed++; }
static const struct ops ops = { resume, resume };
__attribute__((unused)) static void __l2cap_chan_close(struct l2cap_chan *c, int why) { closed++; }
static void l2cap_start_connection(struct l2cap_chan *c) { started++; }
static void l2cap_check_encryption(struct l2cap_chan *c, int e) { }
__attribute__((unused)) static bool l2cap_chan_sec_level_met(struct hci_conn *hcon, struct l2cap_chan *chan) {
 if (chan->min_sec_level <= BT_SECURITY_LOW) return true;
 return test_bit(HCI_CONN_ENCRYPT, &hcon->flags) && hcon->sec_level >= chan->min_sec_level; }
'''


def told(lines, main):
    """The kernel is told that the link's security changed, for its one channel."""
    return LOOP + '''
static void cfm(struct hci_conn *hcon, struct l2cap_chan *c, int status, int encrypt) {
 struct { struct l2cap_chan *chan_l; } link = { c }, *conn = &link; struct l2cap_chan *chan, *tmp; (void) tmp; (void) conn;
#define chan_l chan_l[0]
''' + lines + ''' } } }
static struct l2cap_chan needs(int level, int state) {
 resumed = closed = started = 0;
 return (struct l2cap_chan){ state, level, level, L2CAP_CHAN_CONN_ORIENTED, 0, 0, &ops }; }
int main(void) { struct l2cap_chan c; struct hci_conn on = { 1, BT_SECURITY_MEDIUM }, low = { 1, BT_SECURITY_LOW },
 off = { 0, BT_SECURITY_LOW }, known = { 0, BT_SECURITY_MEDIUM }; (void) on; (void) low; (void) off; (void) known;
''' + main + ' }\n'


class ChannelSecurity(unittest.TestCase):
    def only_ours(self, build, theirs, ours):
        with self.assertRaises(subprocess.CalledProcessError) as fault:
            run_c(build(theirs))
        self.assertTrue(fault.exception.cmd[0].endswith('/test'), 'their side has to compile and then fail')
        run_c(build(ours))

    def on_change(self, main):
        self.only_ours(lambda lines: told(lines, main), *sides(CORE, 'bool unmet, encrypting'))

    def test_a_link_below_the_level_closes_the_channel_and_keeps_what_it_needs(self):
        self.on_change('''
 c = needs(BT_SECURITY_MEDIUM, BT_CONNECTED); cfm(&low, &c, 0, 1);
 assert(closed == 1 && !resumed && c.sec_level == BT_SECURITY_MEDIUM);''')

    def test_a_failed_change_closes_an_open_channel(self):
        self.on_change('c = needs(BT_SECURITY_MEDIUM, BT_CONNECTED); cfm(&off, &c, 5, 0); assert(closed == 1);')

    def test_a_channel_starts_only_once_the_link_is_encrypted(self):
        self.on_change('''
 c = needs(BT_SECURITY_MEDIUM, BT_CONNECT); cfm(&known, &c, 0, 0); assert(!started && !closed);
 cfm(&on, &c, 0, 1); assert(started == 1 && !closed);''')

    def test_what_worked_still_does(self):
        for lines in sides(CORE, 'bool unmet, encrypting'):
            run_c(told(lines, '''
 c = needs(BT_SECURITY_MEDIUM, BT_CONNECTED); cfm(&on, &c, 0, 1); assert(resumed == 1 && !closed);
 c = needs(BT_SECURITY_MEDIUM, BT_CONNECT); cfm(&on, &c, 0, 1); assert(started == 1 && !closed);
 c = needs(BT_SECURITY_LOW, BT_CONNECTED); cfm(&off, &c, 0, 0); assert(resumed == 1 && !closed);
 c = needs(BT_SECURITY_LOW, BT_CONNECT); cfm(&off, &c, 0, 0); assert(started == 1 && !closed);'''))

    def test_a_listener_gets_a_channel_only_when_it_may_answer_it(self):
        self.only_ours(lambda lines: HEAD + '''
struct sock { int sk_state; unsigned long flags; };
#define bt_sk(s) (s)
#define bt_accept_unlink(s)
#define sock_graft(s, n)
#define release_sock(s)
#define sock_put(s)
static bool given(int state) { struct sock child = { state, 0 }, *sk = &child, listens = { 0, 1 << BT_SK_DEFER_SETUP },
 *parent = &listens; void *newsock = sk; int next = 0; (void) next;
 for (int once = 1; once; once = 0) {
''' + lines.split('}\n\n', 1)[1] + '''
 return true; } } return false; }
int main(void) { assert(given(BT_CONNECTED)); assert(given(BT_CONNECT2)); assert(!given(BT_CONNECT)); assert(!given(BT_CONFIG)); }
''', *sides(ACCEPT, 'bt_accept_poll'))

    def test_a_key_that_is_too_short_ends_the_link(self):
        self.only_ours(lambda lines: HEAD + '''
#define HCI_ERROR_AUTH_FAILURE 5
#define hci_encrypt_cfm(c, s)
#define hci_dev_unlock(d)
struct hci_conn { int state; }; static int ended;
static void hci_disconnect(struct hci_conn *c, int why) { ended++; }
static void read(struct hci_conn *conn, int status) { if (!conn) goto done; {
''' + lines + ''' }
int main(void) { struct hci_conn up = { BT_CONNECTED }; (void) hci_disconnect;
 read(NULL, 255); read(&up, 0); assert(!ended); read(&up, 5); assert(ended == 1); }
''', *sides(KEY, 'hci_disconnect'))

    def test_every_way_to_set_a_level_sets_what_the_channel_needs(self):
        text = (PATCHES / SOCK).read_text()
        added = [line for line in text.splitlines() if line.startswith('+') and 'chan->sec_level =' in line]
        self.assertEqual(added, ['+\tchan->sec_level = level;'])
        self.assertGreaterEqual(text.count('+\t\t\tl2cap_sock_set_sec_level('), 7)
        self.assertIn('min_sec_level = sec_level;', (PATCHES / '0081-bluetooth-rfcomm-security-level.patch').read_text())

    def test_the_manifest_carries_each_file_once(self):
        overlays = json.loads((PATCHES / 'manifest.json').read_text())['overlays']
        ours = [o for o in overlays if o['path'].startswith(('net/bluetooth/', 'include/net/bluetooth/'))]
        self.assertEqual(len({o['path'] for o in ours}), len(ours))
        for o in ours:
            self.assertRegex((PATCHES / o['patch']).read_text(), r'Upstream commit [0-9a-f]{40}\s')


if __name__ == '__main__':
    unittest.main()
