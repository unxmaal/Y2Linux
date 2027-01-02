"""What BlueZ makes of the answers of another device: each check fails on BlueZ's own lines and passes on ours."""
from pathlib import Path
import re
import subprocess
import unittest

from test_power import run_c

PATCHES = Path(__file__).resolve().parents[1] / 'buildroot/patches/bluez5_utils'

HEAD = r'''
#include <assert.h>
#include <errno.h>
#include <limits.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#define SDPERR(...)
#define SDPDBG(...)
#define DBG(...)
#define SDP_SEQ8 0x35
'''


def sides(name, file):
    """BlueZ's lines and ours, a pair for each hunk."""
    part = (PATCHES / name).read_text().split(f'+++ b/{file}\n', 1)[1].split('\n--- ', 1)[0]
    hunks = [hunk.splitlines()[1:] for hunk in ('\n' + part).split('\n@@')[1:]]
    return [tuple('\n'.join(line[1:] for line in hunk if line.startswith(sign)) for sign in '-+') for hunk in hunks]


class Answers(unittest.TestCase):
    def only_ours(self, build, theirs, ours):
        with self.assertRaises(subprocess.CalledProcessError) as fault:
            run_c(HEAD + build(*theirs))
        self.assertTrue(fault.exception.cmd[0].endswith('/test'), 'their side has to compile and then fail')
        run_c(HEAD + build(*ours))

    def test_a_sequence_that_cannot_be_read_is_no_element(self):
        [(theirs, ours)] = sides('0010-y2-a-sequence-that-cannot-be-read.patch', 'lib/bluetooth/sdp.c')
        self.only_ours(lambda lines: '''
static void *extract(int *len) { void *d = malloc(8);
''' + lines + '''
 return d; }
int main(void) { int none = 0, some = 2;
 assert(extract(&some)); assert(!extract(&none)); }
''', (theirs,), (ours,))

    def test_a_record_has_room_for_its_own_header(self):
        size, check = sides('0011-y2-a-record-counts-its-own-header.patch', 'lib/bluetooth/sdp.c')
        self.only_ours(lambda size, check: '''
typedef struct { uint8_t *data; uint32_t data_size, buf_size; } buf_t;
static uint32_t counted(uint32_t attributes) { buf_t b = { 0, 0, attributes }, *buf = &b;
''' + size + '''
 return buf->buf_size; }
static bool fits(buf_t *dst, uint32_t len) { uint8_t dtd = dst->data_size ? SDP_SEQ8 : 0; (void) dtd;
''' + check + '''
 return false; }
 return true; }
int main(void) {
 for (uint32_t len = 3; len < 300; len++) {
  uint32_t written = 2 + len + (2 + len > 255);
  assert(counted(len) >= written);
  for (uint32_t room = len; room < len + 5; room++) {
   buf_t first = { 0, 0, room }; assert(!fits(&first, len) || room >= written); }
  buf_t exact = { 0, 0, written }; assert(fits(&exact, len));
  buf_t next = { 0, 100, 99 + len }; assert(!fits(&next, len)); } }
''', (size[0], check[0]), (size[1], check[1]))

    def test_a_record_without_a_class_is_passed_over(self):
        for file, name in (('src/device.c', 'list'), ('src/storage.c', 'svcclass')):
            [(theirs, ours)] = sides('0012-y2-a-record-without-a-class.patch', file)
            self.only_ours(lambda line: f'''
struct list {{ void *data; }} item = {{ "u" }};
static struct list *has;
static int sdp_get_service_classes(int rec, struct list **l) {{ *l = has; return rec; }}
static int used(int rec) {{ struct list *{name};
 do {{
{line}
  return 0;
 }} while (0);
 assert({name}); return 1; }}
int main(void) {{ has = 0; assert(!used(0)); assert(!used(-1)); has = &item; assert(used(0)); }}
''', (theirs,), (ours,))

    def test_an_answer_in_parts_has_an_end(self):
        [(_, ours)] = sides('0020-y2-a-split-answer-has-an-end.patch', 'lib/bluetooth/sdp.c')
        self.only_ours(lambda lines: '''
struct { int err; struct { uint32_t data_size; } rsp_concat_buf; } s, *t = &s;
static int part(int rsp_count) { int status = 0;
''' + lines + '''
 t->rsp_concat_buf.data_size += rsp_count;
end:
 return status; }
int main(void) {
 for (int n = 0; n < 65; n++) assert(!part(1000));
 assert(!part(538)); assert(part(1) == 0xffff && t->err == EPROTO); }
''', ('if (0) goto end;',), (ours,))

    def test_a_read_by_type_answer_has_whole_elements(self):
        [(theirs, ours)] = sides('0013-gatt-validate-read-by-type-responses.patch', 'src/shared/gatt-helpers.c')
        self.only_ours(lambda lines: '''
enum { BT_ATT_OP_READ_BY_TYPE_RSP = 9 };
static bool good(const uint8_t *pdu, uint16_t length) { uint8_t opcode = 9; size_t data_length;
''' + re.sub(r'\n\tdata_length =', '\n return false; }\n data_length =', lines) + '''
 return false; }
 return true; }
int main(void) {
 assert(good((uint8_t[]){ 4, 1, 0, 7, 7 }, 5)); assert(good((uint8_t[]){ 3, 1, 0, 7, 2, 0, 8 }, 7));
 assert(!good((uint8_t[]){ 0, 1, 0 }, 3)); assert(!good((uint8_t[]){ 1, 1, 0 }, 3));
 assert(!good((uint8_t[]){ 9, 1, 0 }, 3)); assert(!good((uint8_t[]){ 4 }, 1)); }
''', (theirs,), (ours,))

    def test_a_notification_without_a_handle_is_dropped(self):
        [(_, ours)] = sides('0014-gatt-short-notifications.patch', 'src/shared/gatt-client.c')
        self.only_ours(lambda lines: '''
static uint16_t left(uint16_t length) {
''' + lines + '''
 length -= 2; return length;
done:
 return 0; }
int main(void) { assert(left(5) == 3); assert(left(2) == 0); assert(left(1) == 0); assert(left(0) == 0); }
''', ('if (0) goto done;',), (ours,))

    def test_a_discovery_ends_its_open_reads(self):
        # The request holds the discovery and is in the client's list, which ends it with the client.
        for name in ('0017-gatt-track-server-features-reads.patch', '0018-gatt-track-database-hash-reads.patch'):
            hunks = sides(name, 'src/shared/gatt-client.c')
            theirs, ours = ('\n'.join(side) for side in zip(*hunks))
            self.assertIn('bt_gatt_read_by_type(client->att', theirs)
            self.assertNotIn('bt_gatt_read_by_type(client->att', ours)
            for line in ('req = request_create(client);', 'req->data = discovery_op_ref(op);',
                         'req->destroy = discovery_op_unref;', 'request_unref(req);',
                         'bt_gatt_request_unref(req->gatt_req);'):
                self.assertIn(line, ours)
        helper = sides('0016-gatt-pending-helper-requests.patch', 'src/shared/gatt-helpers.h')
        self.assertIn('bt_gatt_read_by_type_request', helper[0][1])

    def test_each_patch_names_where_it_comes_from(self):
        for patch in sorted(PATCHES.glob('00[12]*.patch')):
            head = patch.read_text().split('\n--- ', 1)[0]
            self.assertRegex(head, r'Upstream commit [0-9a-f]{40} |Not upstream \(', patch.name)


if __name__ == '__main__':
    unittest.main()
