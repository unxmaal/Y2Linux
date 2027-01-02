// SPDX-License-Identifier: GPL-2.0-only
/* Received data with a length or number that does not fit, by reason; not all of it is refused. */
#include <linux/atomic.h>
#include <linux/ratelimit.h>
#include <linux/sysfs.h>
#include "precomp.h"
#include "../conn.h"

static const char *const reason[RX_REFUSED_NUM] = {
	[RX_REFUSED_CHIP_LENGTH] = "chip_length",
	[RX_REFUSED_HEADER_LENGTH] = "header_length",
	[RX_HEADER_OVER_CHIP] = "header_over_chip",
	[RX_REFUSED_EVENT_LENGTH] = "event_length",
	[RX_REFUSED_TID] = "tid",
	[RX_REFUSED_NETWORK] = "network",
};
static atomic_t refused[RX_REFUSED_NUM];
static struct ratelimit_state limit[RX_REFUSED_NUM] = {
	[0 ... RX_REFUSED_NUM - 1] =
		RATELIMIT_STATE_INIT_FLAGS(limit, 60 * HZ, 1, RATELIMIT_MSG_ON_RELEASE),
};

void nicRxRefused(ENUM_RX_REFUSED_T why, UINT_32 got, UINT_32 against, UINT_32 event)
{
	unsigned count = atomic_inc_return(&refused[why]);

	if (__ratelimit(&limit[why]))
		pr_warn("y2-wifi: received data does not fit: %s, %u against %u, event %u, %u so far\n",
			reason[why], (unsigned)got, (unsigned)against, (unsigned)event, count);
}

ssize_t y2_wifi_rx_refused_show(char *buf)
{
	int n = 0;

	for (unsigned i = 0; i < RX_REFUSED_NUM; i++)
		n += sysfs_emit_at(buf, n, "%s=%u%c", reason[i], atomic_read(&refused[i]),
				   i == RX_REFUSED_NUM - 1 ? '\n' : ' ');
	return n;
}
