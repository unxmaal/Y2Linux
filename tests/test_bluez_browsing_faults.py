"""Four faults of BlueZ's AVRCP browsing path: each check fails on BlueZ's own lines and passes on ours."""
from pathlib import Path
import subprocess
import unittest

from test_power import run_c

PATCHES = Path(__file__).resolve().parents[1] / 'buildroot/patches/bluez5_utils'

HEAD = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#define AVCTP_HEADER_LENGTH 3
#define AVRCP_BROWSING_HEADER_LENGTH 3
#define AVRCP_STATUS_INVALID_PARAM 1
#define cpu_to_be16(v) ((uint16_t)__builtin_bswap16(v))
#define be16_to_cpu(v) ((uint16_t)__builtin_bswap16(v))
__attribute__((unused)) static void bt_put_be16(uint16_t v, void *p) { uint8_t *b = p; b[0] = v >> 8; b[1] = v; }
'''


def sides(name, file):
    """BlueZ's lines and ours, a pair for each hunk."""
    part = (PATCHES / name).read_text().split(f'+++ b/profiles/audio/{file}\n', 1)[1].split('\n--- ', 1)[0]
    hunks = [hunk.splitlines()[1:] for hunk in ('\n' + part).split('\n@@')[1:]]
    return [tuple('\n'.join(line[1:] for line in hunk if line.startswith(sign)) for sign in '-+') for hunk in hunks]


class BrowsingFaults(unittest.TestCase):
    def only_ours(self, build, theirs, ours):
        with self.assertRaises(subprocess.CalledProcessError) as fault:
            run_c(HEAD + build(theirs))
        self.assertTrue(fault.exception.cmd[0].endswith('/test'), 'their side has to compile and then fail')
        run_c(HEAD + build(ours))

    def test_the_whole_player_list_is_answered(self):
        [(theirs, ours)] = sides('0002-y2-the-whole-player-list.patch', 'avrcp.c')
        self.only_ours(lambda line: '''
static unsigned listed(uint32_t start_item, uint32_t end_item) {
 struct { uint16_t num_items; } r = { 0 }, *rsp = &r;
 for (unsigned l = start_item; l < 3; l++) {
''' + line + '''
   break;
  rsp->num_items++; }
 return r.num_items; }
int main(void) {
 assert(listed(0, 0) == 1 && listed(0, 1) == 2 && listed(1, 1) == 1 && listed(0, 9) == 3 && listed(3, 9) == 0);
 assert(listed(1, UINT32_MAX) == 2 && listed(0, UINT32_MAX) == 3); return 0; }''', theirs, ours)

    def test_the_addressed_player_goes_out_in_network_order(self):
        [(theirs, ours)] = sides('0003-y2-the-addressed-player-in-network-order.patch', 'avrcp.c')
        self.only_ours(lambda lines: '''
int main(void) {
 struct { uint16_t id, uid_counter; } p = { 1, 0x0203 }, *player = &p; struct { uint8_t params[5]; } d = { { 0x16 } }, *pdu = &d;
''' + lines + '''
 assert(!memcmp(d.params, "\\x16\\0\\1\\2\\3", 5)); return 0; }''', theirs, ours)

    def test_set_addressed_player_reads_two_bytes_and_answers_one(self):
        [(short, two), (echo, one)] = sides('0004-y2-set-addressed-player-answers-one-byte.patch', 'avrcp.c')

        def build(length, answer):
            return '''
static bool refused(uint16_t len) { uint16_t player_id = 0; (void)player_id;
''' + length + '''
 return true; }
 return false; }
int main(void) { uint16_t len = 2; uint8_t status = 4; struct { uint16_t params_len; } d, *pdu = &d; (void)len; (void)status;
''' + answer + '''
 assert(d.params_len == cpu_to_be16(1)); assert(refused(0) && refused(1) && !refused(2)); return 0; }'''
        self.only_ours(lambda line: build(line, one), short, two)
        self.only_ours(lambda line: build(two, line), echo, one)

    def test_a_browsing_request_is_not_read_past_its_end(self):
        name = '0005-y2-browsing-checks-the-length.patch'
        [(theirs, ours)] = sides(name, 'avctp.c')
        self.only_ours(lambda line: '''
static bool dropped(int ret) {
''' + line + '''
 return true;
 return false; }
int main(void) { assert(dropped(-1) && dropped(0) && dropped(1) && dropped(2) && !dropped(3)); return 0; }''', theirs, ours)
        (no_check, short), (no_length, length) = sides(name, 'avrcp.c')

        def build(first, second):
            return '''
struct avrcp_browsing_header { uint8_t pdu_id; uint16_t param_len; uint8_t params[0]; } __attribute__((packed));
struct avrcp { void *target; };
static int handled;
__attribute__((unused)) static size_t avrcp_browsing_general_reject(uint8_t *o) { o[0] = 0xa0; return 4; }
static size_t answer(struct avrcp *session, uint8_t *operands, size_t operand_count) {
 struct avrcp_browsing_header *pdu = (void *)operands; (void)pdu; (void)session; (void)operand_count;
''' + first + second + '''
 handled++; return 0; }
int main(void) {
 struct avrcp car = { &car }, none = { NULL }; uint8_t b[16];
 for (size_t n = 0; n < 3; n++) { memset(b, 0, sizeof b); assert(answer(&car, b, n) == 4 && b[0] == 0xa0); }
 memcpy(b, "\\x75\\0\\1\\0", 4); assert(answer(&none, b, 4) == 4 && b[0] == 0xa0 && !handled);
 memcpy(b, "\\x75\\0\\1\\0", 4); assert(answer(&car, b, 3) == 4 && !memcmp(b, "\\x75\\0\\1\\1", 4) && !handled);
 memcpy(b, "\\x71\\xff\\xff", 3); assert(answer(&car, b, 13) == 4 && !memcmp(b, "\\x71\\0\\1\\1", 4) && !handled);
 memcpy(b, "\\x75\\0\\1\\0", 4); answer(&car, b, 4); answer(&car, b, 6); assert(handled == 2); return 0; }'''
        self.only_ours(lambda lines: build(lines, length), no_check, short)
        self.only_ours(lambda lines: build(short, lines), no_length, length)


if __name__ == '__main__':
    unittest.main()
