"""Exercise the production fullmac command completion path without hardware."""
from pathlib import Path
import re
import unittest

from test_audio import function
from test_power import run_c

ROOT = Path(__file__).resolve().parents[1]
WIFI = ROOT / 'kernel/platform/connectivity/wifi'


def legacy_function(path, name):
    # Normalize only the legacy declaration spacing for the shared extractor.
    source = path.read_text()
    source = re.sub(r'(?m)^(WLAN_STATUS|VOID)\n' + name + r' \(',
                    r'static \1 ' + name + '(', source)
    return function(source, name)


TYPES = r'''
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#define IN
#define OUT
#define VOID void
#define ASSERT(...)
#define DEBUGFUNC(...)
#define DBGLOG(...)
#define TRUE true
#define FALSE false
#define kalMemCopy memcpy
#define kalMemZero(p, n) memset(p, 0, n)
typedef uint8_t UINT_8, *PUINT_8;
typedef uint16_t UINT_16;
typedef uint32_t UINT_32, *PUINT_32;
typedef uint64_t UINT_64;
typedef bool BOOLEAN;
typedef int BOOL;
typedef void *PVOID;
typedef unsigned WLAN_STATUS;
#define WLAN_STATUS_SUCCESS 0
#define WLAN_STATUS_INVALID_LENGTH 0xc0010014
'''


class Wifi(unittest.TestCase):
    def test_a_refused_frame_leaves_the_next_one_readable(self):
        source = re.sub(r'\b(nicRx\w+) \(', r'\1(', (WIFI/'nic/nic_rx.c').read_text())
        check = function(source, 'nicRxCheckLengths')
        loop = function(source.replace('VOID\nnicRxSDIOAgg', 'static VOID\nnicRxSDIOAgg'),
                        'nicRxSDIOAggReceiveRFBs')
        self.assertIn('kalPacketAlloc(prAdapter->prGlueInfo, RX_BUFFER_SIZE,', source)
        refused = re.search(r'#define RX_BUFFER_SIZE .*?typedef enum _ENUM_RX_REFUSED_T \{.*?\} ENUM_RX_REFUSED_T;',
                            (WIFI/'include/nic/nic_rx.h').read_text(), re.S).group(0)
        config = (WIFI/'include/config.h').read_text()
        size = re.search(r'#define CFG_RX_MAX_PKT_SIZE .*?\)', config).group(0)
        queue = (WIFI/'include/queue.h').read_text().replace('#include "gl_typedef.h"', '')
        run_c(TYPES + queue + size + '\n' + refused + r'''
#define ALIGN_4(n) (((n) + 3u) & ~3u)
#define min_t(t, a, b) ((t)(a) < (t)(b) ? (t)(a) : (t)(b))
#define CFG_RX_COALESCING_BUFFER_SIZE (17 * CFG_RX_MAX_PKT_SIZE)
#define HIF_RX_HW_APPENDED_LEN 4
#define HIF_RX_HDR_SIZE 12
#define EVENT_HDR_SIZE 8
#define HIF_RX_HDR_PACKET_TYPE_MASK 3
#define HIF_RX_HDR_HEADER_OFFSET_MASK 3
#define HIF_RX_PKT_TYPE_EVENT 1
enum { RX_MPDU_TOTAL_COUNT, RX_DROP_TOTAL_COUNT };
typedef struct { UINT_16 u2PacketLen, u2PacketType; UINT_8 ucHerderLenOffset, flags; UINT_16 seq;
 UINT_8 ucStaRecIdx, rest[3]; } HIF_RX_HEADER_T, *P_HIF_RX_HEADER_T;
_Static_assert(sizeof(HIF_RX_HEADER_T) == HIF_RX_HDR_SIZE, "header");
typedef struct { UINT_16 u2PacketLen, u2PacketType; UINT_8 ucEID, ucSeqNum, aucReserved2[2]; } WIFI_EVENT_T;
typedef struct { QUE_ENTRY_T rQueEntry; PUINT_8 pucRecvBuff; P_HIF_RX_HEADER_T prHifRxHdr;
 UINT_8 ucPacketType, ucStaRecIdx; } SW_RFB_T, *P_SW_RFB_T;
typedef struct { QUE_T rFreeSwRfbList, rReceivedRfbList; PUINT_8 pucRxCoalescingBufPtr; UINT_64 count[2]; } *P_RX_CTRL_T;
typedef struct { struct { union { struct { UINT_16 u2NumValidRx0Len, u2NumValidRx1Len,
 au2Rx0Len[16], au2Rx1Len[16]; } u; }; } rRxInfo; } *P_ENHANCE_MODE_DATA_STRUCT_T, *P_SDIO_CTRL_T;
typedef struct { P_SDIO_CTRL_T prSDIOCtrl; __typeof__(*(P_RX_CTRL_T)0) rRxCtrl; } *P_ADAPTER_T;
#define KAL_SPIN_LOCK_DECLARATION()
#define KAL_ACQUIRE_SPIN_LOCK(...)
#define KAL_RELEASE_SPIN_LOCK(...)
#define RX_INC_CNT(c, n) ((c)->count[n]++)
static unsigned refused[RX_REFUSED_NUM];
static void nicRxRefused(ENUM_RX_REFUSED_T why, UINT_32 got, UINT_32 against, UINT_32 event) { refused[why]++; }
#pragma clang diagnostic ignored "-Wunused-but-set-variable" /* prSDIOCtrl, for a mode that is off */
/* Each port hands out its bytes in order, whatever the size of a read. */
static UINT_8 port[2][16 * 65540]; static unsigned put[2], taken[2];
static void take(unsigned p, unsigned n, PUINT_8 to, unsigned room) {
 assert(n && n <= room && taken[p] + n <= put[p]); memcpy(to, port[p] + taken[p], n); taken[p] += n; }
#define HAL_READ_RX_PORT(a, p, n, to, room) take(p, n, to, room)
''' + check + loop + r'''
enum { ROOM = RX_BUFFER_SIZE };
static __typeof__(*(P_ADAPTER_T)0) a; static __typeof__(*(P_SDIO_CTRL_T)0) status;
static UINT_8 wanted[32], n_wanted; static unsigned ends[32];
static unsigned n_free = 40;
static void start(void) {
 memset(&a, 0, sizeof(a)); memset(&status, 0, sizeof(status)); memset(refused, 0, sizeof(refused));
 memset(put, 0, sizeof(put)); memset(taken, 0, sizeof(taken)); n_wanted = 0; a.prSDIOCtrl = &status;
 a.rRxCtrl.pucRxCoalescingBufPtr = aligned_alloc(8, CFG_RX_COALESCING_BUFFER_SIZE + 8 - CFG_RX_COALESCING_BUFFER_SIZE % 8);
 QUEUE_INITIALIZE(&a.rRxCtrl.rFreeSwRfbList); QUEUE_INITIALIZE(&a.rRxCtrl.rReceivedRfbList);
 for (unsigned i = 0; i < n_free; i++) {
  P_SW_RFB_T r = calloc(1, sizeof(*r)); r->pucRecvBuff = malloc(ROOM + 8); memset(r->pucRecvBuff, 0xee, ROOM);
  memset(r->pucRecvBuff + ROOM, 0x5a, 8); r->prHifRxHdr = (P_HIF_RX_HEADER_T)r->pucRecvBuff;
  QUEUE_INSERT_TAIL(&a.rRxCtrl.rFreeSwRfbList, &r->rQueEntry);
 }
}
static void frame(unsigned p, unsigned chip, unsigned header, unsigned type, bool good) {
 HIF_RX_HEADER_T h = {.u2PacketLen = header, .u2PacketType = type, .ucStaRecIdx = put[p] / 4 % 251};
 UINT_8 *at = port[p] + put[p]; UINT_16 *n = p ? &status.rRxInfo.u.u2NumValidRx1Len : &status.rRxInfo.u.u2NumValidRx0Len;
 (p ? status.rRxInfo.u.au2Rx1Len : status.rRxInfo.u.au2Rx0Len)[(*n)++] = chip;
 memset(at, h.ucStaRecIdx, ALIGN_4(chip + 4)); memcpy(at, &h, sizeof(h)); put[p] += ALIGN_4(chip + 4);
 if (good) { ends[n_wanted] = ALIGN_4(chip + 4); wanted[n_wanted++] = h.ucStaRecIdx; }
}
static void finish(unsigned bad) {
 nicRxSDIOAggReceiveRFBs(&a);
 assert(a.rRxCtrl.rReceivedRfbList.u4NumElem == n_wanted && a.rRxCtrl.count[RX_MPDU_TOTAL_COUNT] == n_wanted);
 assert(a.rRxCtrl.rFreeSwRfbList.u4NumElem == n_free - n_wanted && a.rRxCtrl.count[RX_DROP_TOTAL_COUNT] == bad);
 for (unsigned i = 0; i < n_wanted; i++) {
  P_SW_RFB_T r; QUEUE_REMOVE_HEAD(&a.rRxCtrl.rReceivedRfbList, r, P_SW_RFB_T);
  assert(r->ucStaRecIdx == wanted[i]);
  /* What the chip delivered is there; what it did not is zero, never an older frame. */
  for (unsigned k = HIF_RX_HDR_SIZE; k < r->prHifRxHdr->u2PacketLen; k++) assert(r->pucRecvBuff[k] == (k < ends[i] ? wanted[i] : 0));
  for (unsigned k = 0; k < 8; k++) assert(r->pucRecvBuff[ROOM + k] == 0x5a);
 }
 assert(!status.rRxInfo.u.u2NumValidRx0Len && !status.rRxInfo.u.u2NumValidRx1Len);
}
int main(void) {
 /* The largest frame passes, sixteen on each port. */
 start(); for (unsigned i = 0; i < 32; i++) frame(i / 16, CFG_RX_MAX_PKT_SIZE, CFG_RX_MAX_PKT_SIZE, 0, true);
 finish(0); assert(taken[0] == put[0] && taken[1] == put[1]);
 /* Good frames before, between and after refused ones; refused last; then the other port. */
 start();
 frame(0, 100, 100, 0, true); frame(0, CFG_RX_MAX_PKT_SIZE + 1, 100, 0, false); frame(0, 61, 61, 0, true);
 frame(0, 64, 2353, 0, false); frame(0, 1514, 1514, 0, true); frame(0, 64, 11, 0, false); frame(0, 9, 8, 1, true);
 frame(0, 64, 7, 1, false); frame(0, 65535, 64, 0, false); frame(0, 40, 38, 0, true); frame(0, 4, 4, 0, false);
 frame(1, 200, 200, 0, true); frame(1, 3000, 3000, 0, false);
 finish(7); assert(refused[RX_REFUSED_CHIP_LENGTH] == 3 && refused[RX_REFUSED_HEADER_LENGTH] == 4);
 assert(taken[0] == put[0] && taken[1] == put[1]);
 /* A header length above the chip's is counted and kept. */
 start(); frame(0, 64, 300, 0, true); frame(0, 20, 2352, 1, true); frame(0, 100, 100, 0, true);
 finish(0); assert(refused[RX_HEADER_OVER_CHIP] == 2 && taken[0] == put[0]);
 /* Exactly enough free buffers over several reads, then one too few: the port keeps its frames. */
 n_free = 16; start(); for (unsigned i = 0; i < 15; i++) frame(0, 3900, 3900, 0, false);
 frame(0, 300, 300, 0, true); finish(15); assert(taken[0] == put[0]);
 n_free = 5; start(); for (unsigned i = 0; i < 3; i++) frame(0, 100, 100, 0, true);
 for (unsigned i = 0; i < 4; i++) frame(1, 200, 200, 0, false);
 finish(0); assert(taken[0] == put[0] && !taken[1]);
 /* The chip names them again; with buffers back they are read from the right place. */
 for (unsigned i = 0; i < 3; i++) { P_SW_RFB_T r = calloc(1, sizeof(*r)); r->pucRecvBuff = malloc(ROOM + 8);
  memset(r->pucRecvBuff + ROOM, 0x5a, 8); r->prHifRxHdr = (P_HIF_RX_HEADER_T)r->pucRecvBuff; QUEUE_INSERT_TAIL(&a.rRxCtrl.rFreeSwRfbList, &r->rQueEntry); }
 memset(a.rRxCtrl.count, 0, sizeof(a.rRxCtrl.count)); put[1] = 0; n_wanted = 0;
 for (unsigned i = 0; i < 4; i++) frame(1, 200, 200, 0, true);
 finish(0); assert(taken[1] == put[1]); n_free = 40;
 /* More than one read's worth. */
 start(); for (unsigned i = 0; i < 15; i++) frame(0, 3900, 3900, 0, false);
 frame(0, 300, 300, 0, true); finish(15); assert(taken[0] == put[0]);
}
''')

    def test_a_long_wps_element_is_refused(self):
        store = legacy_function(WIFI/'common/wlan_oid.c', 'wlanoidSetWSCAssocInfo')
        run_c(TYPES + r'''
struct glue { UINT_8 aucWSCAssocInfoIE[200], after[8]; UINT_16 u2WSCAssocInfoIELen; };
typedef struct { struct glue *prGlueInfo; } *P_ADAPTER_T;
''' + store + r'''
int main(void) {
 static struct glue g; __typeof__(*(P_ADAPTER_T)0) a = {&g}; UINT_8 in[257]; UINT_32 n = 0;
 memset(in, 7, sizeof(in));
 assert(wlanoidSetWSCAssocInfo(&a, in, 200, &n) == WLAN_STATUS_SUCCESS && n == 200 && g.u2WSCAssocInfoIELen == 200);
 assert(wlanoidSetWSCAssocInfo(&a, in, 201, &n) == WLAN_STATUS_INVALID_LENGTH && !g.u2WSCAssocInfoIELen);
 for (unsigned i = 0; i < 8; i++) assert(!g.after[i]);
}
''')

    def test_tx_power_oid_completes_on_actual_command_queue_transmit(self):
        callbacks = '\n'.join(legacy_function(WIFI/'nic/nic_cmd_event.c', n)
                              for n in ('nicCmdEventSetCommon', 'nicOidCmdTimeoutCommon'))
        producer = legacy_function(WIFI/'common/wlan_oid.c', 'wlanoidSetTxPower')
        consumer = legacy_function(WIFI/'common/wlan_lib.c', 'wlanProcessCommandQueue')
        queue = (WIFI/'include/queue.h').read_text().replace('#include "gl_typedef.h"', '')
        run_c(r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#define IN
#define OUT
#define VOID void
#define DBG 0
#define ASSERT assert
#define DEBUGFUNC(...)
#define DBGLOG(...)
#define TRUE true
#define FALSE false
typedef uint8_t UINT_8, *PUINT_8;
typedef uint32_t UINT_32, *PUINT_32;
typedef bool BOOLEAN;
typedef void *PVOID;
typedef unsigned WLAN_STATUS;
#define WLAN_STATUS_SUCCESS 0
#define WLAN_STATUS_PENDING 0x103
#define WLAN_STATUS_FAILURE 0xc0000001
#define WLAN_STATUS_RESOURCES 0xc000009a
#define CMD_ID_SET_TXPWR_CTRL 0x38
''' + queue + r'''
enum { COMMAND_TYPE_GENERAL_IOCTL, COMMAND_TYPE_NETWORK_IOCTL,
       COMMAND_TYPE_SECURITY_FRAME, COMMAND_TYPE_MANAGEMENT_FRAME };
enum { FRAME_ACTION_DROP_PKT, FRAME_ACTION_QUEUE_PKT, FRAME_ACTION_TX_PKT };
enum { FRAME_TYPE_802_1X, FRAME_TYPE_MMPDU };
typedef unsigned ENUM_FRAME_ACTION_T;
typedef struct adapter *P_ADAPTER_T;
typedef struct command *P_CMD_INFO_T;
typedef void (*PFN_CMD_DONE_HANDLER)(P_ADAPTER_T, P_CMD_INFO_T, PUINT_8);
typedef void (*PFN_CMD_TIMEOUT_HANDLER)(P_ADAPTER_T, P_CMD_INFO_T);
struct glue { unsigned completions, status, length; };
struct adapter { struct glue *prGlueInfo; QUE_T rPendingCmdQueue; };
struct command {
 QUE_ENTRY_T queue;
 unsigned eCmdType, eNetworkType, ucStaRecIndex, u4SetInfoLen, u4InformationBufferLength;
 bool fgIsOid, fgSetQuery;
 PVOID prPacket;
 PUINT_8 pucInfoBuffer;
 PFN_CMD_DONE_HANDLER pfCmdDoneHandler;
 PFN_CMD_TIMEOUT_HANDLER pfCmdTimeoutHandler;
};
typedef struct { unsigned ucNetworkType, ucStaRecIndex; } *P_MSDU_INFO_T;
#define KAL_SPIN_LOCK_DECLARATION()
#define KAL_ACQUIRE_SPIN_LOCK(...)
#define KAL_RELEASE_SPIN_LOCK(...)
static QUE_T commands;
static struct command command;
static unsigned send_result, sent, freed;
static unsigned char wire[64];
static void kalOidComplete(struct glue *g, bool set, unsigned n, unsigned status) {
 assert(set); g->completions++; g->status=status; g->length=n;
}
''' + callbacks + r'''
static WLAN_STATUS wlanSendSetQueryCmd(P_ADAPTER_T a, UINT_8 cid,
 BOOLEAN set, BOOLEAN response, BOOLEAN oid, PFN_CMD_DONE_HANDLER done,
 PFN_CMD_TIMEOUT_HANDLER timeout, UINT_32 n, PUINT_8 buf, PVOID result, UINT_32 length) {
 assert(cid==0x38 && set && !response && oid && n==28 && !result && !length);
 assert(!commands.u4NumElem);
 memcpy(wire,buf,n); memset(&command,0,sizeof(command));
 command.eCmdType=COMMAND_TYPE_NETWORK_IOCTL; command.fgIsOid=oid;
 command.fgSetQuery=set; command.u4SetInfoLen=n; command.pucInfoBuffer=wire;
 command.pfCmdDoneHandler=done; command.pfCmdTimeoutHandler=timeout;
 QUEUE_INSERT_TAIL(&commands,&command.queue);
 return WLAN_STATUS_PENDING;
}
static WLAN_STATUS wlanSendCommand(P_ADAPTER_T a, P_CMD_INFO_T c) {
 sent++; assert(c==&command); return send_result;
}
static void cmdBufFreeCmdInfo(P_ADAPTER_T a, P_CMD_INFO_T c) { assert(c==&command); freed++; }
static void wlanReleaseCommand(P_ADAPTER_T a, P_CMD_INFO_T c) { assert(0); }
static ENUM_FRAME_ACTION_T qmGetFrameAction(P_ADAPTER_T a, unsigned n,
 unsigned s, P_MSDU_INFO_T m, unsigned type) { assert(0); return 0; }
''' + producer + consumer + r'''
static struct glue glue;
static struct adapter adapter={.prGlueInfo=&glue};
static unsigned char power[28];
static void start(void) {
 unsigned used=0;
 memset(&glue,0,sizeof(glue)); sent=freed=0; send_result=WLAN_STATUS_SUCCESS;
 QUEUE_INITIALIZE(&commands); QUEUE_INITIALIZE(&adapter.rPendingCmdQueue);
 assert(wlanoidSetTxPower(&adapter,power,sizeof(power),&used)==WLAN_STATUS_PENDING);
 assert(!memcmp(wire,power,sizeof(power))); /* channel/power bytes unchanged */
}
int main(void) {
 for(unsigned i=0;i<sizeof(power);i++) power[i]=(unsigned char)(i*7);
 /* Actual old failure: successful transmission frees the no-response OID
  * without waking its waiter when the completion callback is absent. */
 start(); command.pfCmdDoneHandler=NULL;
 wlanProcessCommandQueue(&adapter,&commands);
 assert(sent==1 && freed==1 && !glue.completions && !commands.u4NumElem);
 /* Corrected producer + actual consumer must complete exactly once. */
 start(); wlanProcessCommandQueue(&adapter,&commands);
 assert(sent==1 && freed==1 && glue.completions==1 && glue.status==WLAN_STATUS_SUCCESS);
 assert(!commands.u4NumElem && !adapter.rPendingCmdQueue.u4NumElem);
 /* TX failure remains failure, and exhausted credits do not imply success. */
 start(); send_result=WLAN_STATUS_FAILURE; wlanProcessCommandQueue(&adapter,&commands);
 assert(glue.completions==1 && glue.status==WLAN_STATUS_FAILURE && freed==1);
 start(); send_result=WLAN_STATUS_RESOURCES; wlanProcessCommandQueue(&adapter,&commands);
 assert(commands.u4NumElem==1 && !glue.completions && !freed);
 send_result=WLAN_STATUS_SUCCESS; wlanProcessCommandQueue(&adapter,&commands);
 assert(glue.completions==1 && glue.status==WLAN_STATUS_SUCCESS && freed==1);
 /* A queued timeout still fails; unrelated non-OID commands don't complete an OID. */
 start(); assert(command.pfCmdTimeoutHandler);
 command.pfCmdTimeoutHandler(&adapter,&command);
 assert(glue.completions==1 && glue.status==WLAN_STATUS_FAILURE);
 start(); command.fgIsOid=FALSE; wlanProcessCommandQueue(&adapter,&commands);
 assert(!glue.completions && freed==1);
}
''')

    def test_waiting_for_the_firmware_download_gives_the_processor_away(self):
        """A spin here kept Bluetooth from sending for 0.7 s on one core (Y2Reborn #395)."""
        wait = legacy_function(WIFI/'nic/nic_rx.c', 'nicRxWaitResponse')
        section = legacy_function(WIFI/'common/wlan_lib.c', 'wlanImageSectionDownload')
        self.assertIn('cond_resched();', section)
        self.assertNotIn('kalUdelay', wait)
        run_c(r'''
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#define IN
#define OUT
#define ASSERT assert
#define DEBUGFUNC(...)
#define DBGLOG(module, level, message) note message
#define DBGLOG_MEM8(...)
static void note(const char *format, ...) { (void)format; }
#define TRUE true
#define FALSE false
typedef uint8_t UINT_8, *PUINT_8;
typedef uint32_t UINT_32, UINT32, *PUINT_32;
typedef int BOOL;
typedef unsigned WLAN_STATUS;
typedef void *P_ADAPTER_T;
#define WLAN_STATUS_SUCCESS 0
#define WLAN_STATUS_FAILURE 0xc0000001
#define RX_RESPONSE_TIMEOUT 1000
static unsigned slept_us, answer_after_us;
static UINT_32 kalGetTimeTick(void) { return 1 + slept_us / 1000; }
static void usleep_range(unsigned low, unsigned high) { assert(low && low < high); slept_us += low; }
#define HAL_MCR_RD(a, r, v) (*(v) = slept_us >= answer_after_us ? 12 : 0)
#define HAL_PORT_RD(a, p, l, b, m) ((b)[0] = 7)
#define kalMemZero(p, n) memset(p, 0, n)
''' + wait + r'''
int main(void) {
 UINT_8 reply[16] = {[15] = 9}; UINT_32 length = 0; int adapter;
 answer_after_us = 3000;
 assert(nicRxWaitResponse(&adapter, 0, reply, sizeof(reply), &length) == WLAN_STATUS_SUCCESS);
 assert(length == 12 && reply[0] == 7 && !reply[15] && slept_us == 3000);
 /* A chip that never answers still ends in the timeout. */
 answer_after_us = -1u;
 assert(nicRxWaitResponse(&adapter, 0, reply, sizeof(reply), &length) == WLAN_STATUS_FAILURE);
}
''')
