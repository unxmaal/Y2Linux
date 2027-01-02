/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The list of files umtprd keeps for a connection: deleted files leave nothing behind, and a handle
 * is never given out twice. argv: an empty folder. */
#include "buildconf.h"
#include <assert.h>
#include <fcntl.h>
#include <inttypes.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "mtp.h"
#include "mtp-safe.h"
extern mtp_ctx *mtp_context;

enum { ROUNDS = 300, FILES = 400, KEPT = 3000 };
static mtp_ctx ctx;
static uint32_t store;

static fs_entry *file(const char *name, uint32_t parent)
{
    filefoundinfo info;
    memset(&info, 0, sizeof info);
    snprintf(info.filename, sizeof info.filename, "%s", name);
    fs_entry *entry = add_entry(ctx.fs_db, &info, parent, store);
    assert(entry && !strcmp(entry->name, name) && entry->parent == parent && !entry->flags);
    assert(entry->file_descriptor == -1 && entry->watch_descriptor == -1 && !entry->y2_upload);
    return entry;
}

static unsigned blocks(void)
{
    unsigned count = 0;
    for (fs_entry_pool_block *block = ctx.fs_db->pool_head; block; block = block->next) count++;
    return count;
}

int main(int argc, char **argv)
{
    char name[64];
    assert(argc == 2);
    mtp_context = &ctx;
    pthread_mutex_init(&ctx.inotify_mutex, NULL);
    assert(!y2_fs_init(argv[1], NULL, NULL));
    store = mtp_add_storage(&ctx, argv[1], "Internal Storage", -1, -1, 0);
    assert(store && store != UINT32_MAX);
    ctx.fs_db = init_fs_db(&ctx); assert(ctx.fs_db);
    assert(alloc_root_entry(ctx.fs_db, store));

    static uint32_t kept[KEPT];
    for (int i = 0; i < KEPT; i++) {
        snprintf(name, sizeof name, "kept %d", i);
        kept[i] = file(name, 0)->handle;
    }
    unsigned before = blocks();
    uint32_t last = kept[KEPT - 1], first_gone = 0;
    int descriptor = -1;
    for (int round = 0; round < ROUNDS; round++) {
        fs_entry *entries[FILES];
        for (int i = 0; i < FILES; i++) {
            /* The same names again and again, as a sync that replaces files. */
            snprintf(name, sizeof name, "song %d", i);
            entries[i] = file(name, 7);
            assert(entries[i]->handle > last);
            last = entries[i]->handle;
            assert(get_entry_by_handle(ctx.fs_db, last) == entries[i]);
        }
        if (!round) {
            first_gone = entries[0]->handle;
            descriptor = entries[0]->file_descriptor = open("/dev/null", O_RDONLY);
            assert(descriptor >= 0);
        }
        for (int i = 0; i < FILES; i++) entries[i]->flags |= ENTRY_IS_DELETED;
        assert(!get_entry_by_handle(ctx.fs_db, last));
    }
    assert(!get_entry_by_handle(ctx.fs_db, first_gone));
    assert(fcntl(descriptor, F_GETFD) < 0);
    printf("%u blocks before, %u after %d files\n", before, blocks(), ROUNDS * FILES);
    assert(blocks() <= before + 1);

    /* What is there stays there, once each, by handle, by name and in the list. */
    for (int i = 0; i < KEPT; i++) {
        filefoundinfo info;
        memset(&info, 0, sizeof info);
        snprintf(info.filename, sizeof info.filename, "kept %d", i);
        fs_entry *entry = get_entry_by_handle(ctx.fs_db, kept[i]);
        assert(entry && !strcmp(entry->name, info.filename));
        assert(search_entry(ctx.fs_db, &info, 0, store) == entry);
    }
    int seen = 0;
    init_search_handle(ctx.fs_db, 0, store);
    while (get_next_child_handle(ctx.fs_db)) seen++;
    assert(seen == KEPT);

    /* A look through a folder that is half way goes on over what was taken out meanwhile. */
    init_search_handle(ctx.fs_db, 0, store);
    fs_entry *at = get_next_child_handle(ctx.fs_db);
    assert(at->handle == kept[KEPT - 1]);
    for (int i = KEPT - 2; i >= 1000; i--) get_entry_by_handle(ctx.fs_db, kept[i])->flags |= ENTRY_IS_DELETED;
    for (int i = 0; i < 3000; i++) { snprintf(name, sizeof name, "more %d", i); file(name, 7); }
    for (int i = 999; i >= 0; i--) assert(get_next_child_handle(ctx.fs_db)->handle == kept[i]);
    assert(!get_next_child_handle(ctx.fs_db));

    /* The last number is no handle: it says "every object" and "none". */
    ctx.fs_db->next_handle = 0xFFFFFFFE;
    assert(file("the last", 7)->handle == 0xFFFFFFFE);
    filefoundinfo info;
    memset(&info, 0, sizeof info);
    strcpy(info.filename, "one too many");
    assert(!add_entry(ctx.fs_db, &info, 7, store));
    deinit_fs_db(ctx.fs_db);
    puts("handles ok");
    return 0;
}
