"""BlueZ tells the player which device a button was pressed on."""
from pathlib import Path
import unittest
from unittest import mock

from test_power import run_c
from tools.production import build

ROOT = Path(__file__).resolve().parents[1]
PATCH = ROOT / 'buildroot/patches/bluez5_utils/0001-y2-a-press-names-its-device.patch'


def added(name):
    """What the patch adds to one file, hunk after hunk."""
    part = PATCH.read_text().split(f'+++ b/profiles/audio/{name}\n', 1)[1].split('\n--- ', 1)[0]
    hunks = [hunk.splitlines()[1:] for hunk in part.split('\n@@')]
    return ['\n'.join(line[1:] for line in hunk if line.startswith('+')) for hunk in hunks]


STAND_IN = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
#define DBUS_TYPE_OBJECT_PATH 'o'
#define DBUS_TYPE_INVALID 0
struct avrcp { const char *dev; };
static const char *sent = "nothing";
static void dbus_message_append_args(int m, int t, const char **v, int e) { sent = *v; }
#define device_get_path(d) (d)
'''


class Press(unittest.TestCase):
    def test_the_call_has_the_device_only_while_a_press_is_passed_on(self):
        state, append = added('media.c')
        local, handler = added('avrcp.c')
        run_c(STAND_IN + state + '''
static bool send(struct avrcp *s) { int msg = 0; sent = "none"; ''' + append + '''
 return s != NULL; }
struct handler { bool (*func)(struct avrcp *); };
static bool pass(struct avrcp *session, struct handler *handler) {
''' + local + handler + '''
}
int main(void) {
 struct avrcp car = { "/car" }, pods = { "/pods" }; struct handler h = { send };
 assert(send(&car) && !strcmp(sent, "none"));
 assert(pass(&car, &h) && !strcmp(sent, "/car"));
 assert(pass(&pods, &h) && !strcmp(sent, "/pods"));
 assert(send(&car) && !strcmp(sent, "none"));
 return 0;
}''')

    def test_a_resumed_build_notices_a_changed_patch(self):
        def key(tree):
            def output(line, **_):
                return tree if 'bluez5' in line[-1] else 'same'
            with mock.patch.object(build.subprocess, 'check_output', output), \
                 mock.patch.object(Path, 'read_text', return_value=''), \
                 mock.patch.object(Path, 'read_bytes', return_value=b''):
                return build.expensive_package_inputs(ROOT, ROOT, False).get('bluez5_utils')
        self.assertNotEqual(key('one'), key('two'))
