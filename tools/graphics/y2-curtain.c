/* The picture between two programs: y2-curtain PID open|back
 *
 * It takes a copy of the display's open file from the program in front (PID), puts a copy of its last
 * picture on and keeps the display for itself: the program can't turn the panel off on its way out.
 * Three dots move on the picture: "open" leaves it as it is (Reborn drew it for this), "back" darkens
 * it.  Once the program is gone it lets go of the display without taking the picture away; the next
 * program draws over it, and the curtain ends.  It also ends when its stdin is closed.
 *
 * On stdout: "1" when the picture is up (the program may be ended), "2" when the display is free
 * (the next one may start).  Any failure: it ends, and the switch happens in the dark as without it.
 *
 * SPDX-License-Identifier: GPL-2.0-only */
#define _GNU_SOURCE
#include <dirent.h>
#include <drm_fourcc.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#include <xf86drm.h>
#include <xf86drmMode.h>

enum { FRAME_MS = 33, DARKEN_FRAMES = 7, LONGEST_MS = 40000, DOTS = 3, DOT_GAP = 20, DOT_RADIUS = 4 };
#define DARKEST 40 /* of 256: how bright the left program's picture stays */

typedef struct {
    int theirs, ours; /* the program's open file of the display, and one of its own */
    int program;      /* pidfd */
    bool holds;       /* the display is its own */
    uint32_t crtc, connector, fb;
    drmModeModeInfo mode;
    unsigned width, height, pitch;
    uint32_t *shown, *picture; /* the buffer on the panel, and the picture as it was */
} curtain;

static volatile sig_atomic_t stopped;
static void stop(int signal) { (void)signal; stopped = 1; }

static void tell(const char *what) {
    if (write(STDOUT_FILENO, what, 2) != 2) stopped = 1;
}

static long now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000L + t.tv_nsec / 1000000;
}

/* The program's display file: the one card it may set pictures with. */
static bool take_display(curtain *c, const char *pid) {
    char folder[64], name[330], card[64];
    snprintf(folder, sizeof(folder), "/proc/%s/fd", pid);
    DIR *list = opendir(folder);
    if (!list) return false;
    for (struct dirent *entry; c->theirs < 0 && (entry = readdir(list));) {
        snprintf(name, sizeof(name), "%s/%s", folder, entry->d_name);
        ssize_t n = readlink(name, card, sizeof(card) - 1);
        if (n <= 0) continue;
        card[n] = 0;
        if (strncmp(card, "/dev/dri/card", 13)) continue;
        int fd = (int)syscall(SYS_pidfd_getfd, c->program, atoi(entry->d_name), 0);
        if (fd < 0) continue;
        drmModeRes *has = drmIsMaster(fd) ? drmModeGetResources(fd) : NULL;
        if (has && has->count_crtcs > 0 && has->count_connectors > 0) {
            c->theirs = fd;
            c->ours = open(card, O_RDWR | O_CLOEXEC);
        } else {
            close(fd);
        }
        drmModeFreeResources(has);
    }
    closedir(list);
    return c->theirs >= 0 && c->ours >= 0;
}

/* The lit CRTC with its connector; the framebuffer on it, or 0. */
static uint32_t find_output(curtain *c) {
    uint32_t fb = 0;
    drmModeRes *has = drmModeGetResources(c->theirs);
    for (int i = 0; has && !fb && i < has->count_crtcs; i++) {
        drmModeCrtc *crtc = drmModeGetCrtc(c->theirs, has->crtcs[i]);
        if (crtc && crtc->mode_valid && crtc->buffer_id) {
            fb = crtc->buffer_id;
            c->crtc = crtc->crtc_id;
            c->mode = crtc->mode;
        }
        drmModeFreeCrtc(crtc);
    }
    for (int i = 0; fb && !c->connector && i < has->count_connectors; i++) {
        drmModeConnector *connector = drmModeGetConnectorCurrent(c->theirs, has->connectors[i]);
        drmModeEncoder *encoder = connector ? drmModeGetEncoder(c->theirs, connector->encoder_id) : NULL;
        if (encoder && encoder->crtc_id == c->crtc) c->connector = connector->connector_id;
        drmModeFreeEncoder(encoder);
        drmModeFreeConnector(connector);
    }
    drmModeFreeResources(has);
    return c->connector ? fb : 0;
}

static bool make_buffer(curtain *c) {
    c->width = c->mode.hdisplay;
    c->height = c->mode.vdisplay;
    if (c->width < 320 || c->width > 1024 || c->height < 240 || c->height > 1024) return false;
    struct drm_mode_create_dumb make = {.width = c->width, .height = c->height, .bpp = 32};
    if (drmIoctl(c->ours, DRM_IOCTL_MODE_CREATE_DUMB, &make)) return false;
    c->pitch = make.pitch;
    uint32_t handles[4] = {make.handle}, pitches[4] = {make.pitch}, offsets[4] = {0};
    if (drmModeAddFB2(c->ours, c->width, c->height, DRM_FORMAT_XRGB8888, handles, pitches, offsets, &c->fb, 0))
        return false;
    struct drm_mode_map_dumb map = {.handle = make.handle};
    if (drmIoctl(c->ours, DRM_IOCTL_MODE_MAP_DUMB, &map)) return false;
    c->shown = mmap(NULL, make.size, PROT_READ | PROT_WRITE, MAP_SHARED, c->ours, (off_t)map.offset);
    c->picture = calloc((size_t)c->width * c->height, 4);
    return c->shown != MAP_FAILED && c->picture;
}

/* What the program shows now; black when it can't be read. */
static void copy_picture(curtain *c, uint32_t fb) {
    drmModeFB2 *from = drmModeGetFB2(c->theirs, fb);
    if (!from) return;
    bool plain = from->pixel_format == DRM_FORMAT_XRGB8888 || from->pixel_format == DRM_FORMAT_ARGB8888;
    int memory = -1;
    if (plain && from->width >= c->width && from->height >= c->height && from->pitches[0] >= c->width * 4 &&
        from->handles[0] && !drmPrimeHandleToFD(c->theirs, from->handles[0], DRM_CLOEXEC, &memory)) {
        size_t size = from->offsets[0] + (size_t)from->pitches[0] * c->height;
        uint8_t *pixels = mmap(NULL, size, PROT_READ, MAP_SHARED, memory, 0);
        if (pixels != MAP_FAILED) {
            for (unsigned y = 0; y < c->height; y++)
                memcpy(c->picture + (size_t)y * c->width, pixels + from->offsets[0] + (size_t)y * from->pitches[0],
                       (size_t)c->width * 4);
            munmap(pixels, size);
        }
        close(memory);
    }
    drmModeFreeFB2(from);
}

/* The program's last page flip may still be under way: that is over within a frame or two. */
static bool put_on(curtain *c, int display) {
    for (int again = 0; again < 20; again++) {
        if (!drmModeSetCrtc(display, c->crtc, c->fb, 0, 0, &c->connector, 1, &c->mode)) return true;
        if (errno != EBUSY) return false;
        poll(NULL, 0, 8);
    }
    return false;
}

/* From the program's hands into its own, the picture on all the while. */
static bool take_over(curtain *c) {
    if (!put_on(c, c->theirs) || drmDropMaster(c->theirs)) return false;
    if (drmSetMaster(c->ours)) {
        drmSetMaster(c->theirs);
        return false;
    }
    close(c->theirs);
    c->theirs = -1;
    c->holds = true;
    return true;
}

static uint32_t mix(uint32_t from, uint32_t to, unsigned part /* of 256 */) {
    uint32_t out = 0;
    for (int shift = 0; shift < 24; shift += 8) {
        unsigned a = from >> shift & 255, b = to >> shift & 255;
        out |= ((a * (256 - part) + b * part) >> 8) << shift;
    }
    return out;
}

/* Rows top..bottom of the picture at this brightness. */
static void lay(curtain *c, unsigned top, unsigned bottom, unsigned bright) {
    for (unsigned y = top; y < bottom && y < c->height; y++) {
        uint32_t *to = c->shown + (size_t)y * c->pitch / 4, *from = c->picture + (size_t)y * c->width;
        for (unsigned x = 0; x < c->width; x++) to[x] = mix(0, from[x], bright);
    }
}

static void dots(curtain *c, unsigned middle, unsigned bright, long ms) {
    int cx = (int)c->width / 2;
    uint32_t under = c->picture[(size_t)middle * c->width + (unsigned)cx - DOT_GAP / 2];
    unsigned light = ((under >> 16 & 255) * 2 + (under >> 8 & 255) * 5 + (under & 255)) / 8 * bright / 256;
    uint32_t ink = light > 128 ? 0x101318 : 0xF6F6F8;
    for (int i = 0; i < DOTS; i++) {
        /* Each brightens and fades in 900 ms, a sixth of it after the one before. */
        long at = (ms - i * 150 + 9000) % 900;
        unsigned glow = (unsigned)(at < 450 ? at : 900 - at) * 200 / 450 + 50;
        int x0 = cx + (i - DOTS / 2) * DOT_GAP;
        for (int dy = -DOT_RADIUS - 1; dy <= DOT_RADIUS + 1; dy++)
            for (int dx = -DOT_RADIUS - 1; dx <= DOT_RADIUS + 1; dx++) {
                /* The edge in quarters of a pixel, squared: soft enough at this size. */
                int far = dx * dx + dy * dy, full = DOT_RADIUS * DOT_RADIUS;
                int edge = (DOT_RADIUS + 1) * (DOT_RADIUS + 1);
                if (far >= edge) continue;
                unsigned part = far <= full ? 256 : (unsigned)(edge - far) * 256 / (unsigned)(edge - full);
                size_t y = middle + (unsigned)dy, x = (unsigned)(x0 + dx);
                uint32_t base = mix(0, c->picture[y * c->width + x], bright);
                c->shown[y * c->pitch / 4 + x] = mix(base, ink, part * glow / 256);
            }
    }
}

/* Its own picture is still the one on the panel. */
static bool still_up(curtain *c) {
    drmModeCrtc *crtc = drmModeGetCrtc(c->ours, c->crtc);
    bool up = crtc && crtc->buffer_id == c->fb;
    drmModeFreeCrtc(crtc);
    return up;
}

/* The program has ended: the picture stays, the display is free for the next one. */
static bool let_go(curtain *c) {
    bool up = still_up(c) || put_on(c, c->ours);
    c->holds = false;
    return !drmDropMaster(c->ours) && up;
}

int main(int argc, char **argv) {
    if (argc != 3 || (strcmp(argv[2], "open") && strcmp(argv[2], "back"))) return 2;
    bool back = !strcmp(argv[2], "back");
    curtain c = {.theirs = -1, .ours = -1};
    signal(SIGTERM, stop);
    signal(SIGPIPE, SIG_IGN);
    c.program = (int)syscall(SYS_pidfd_open, atoi(argv[1]), 0);
    if (c.program < 0 || !take_display(&c, argv[1])) return 1;
    uint32_t fb = find_output(&c);
    if (!fb || !make_buffer(&c)) return 1;
    copy_picture(&c, fb);
    lay(&c, 0, c.height, 256);
    if (!take_over(&c)) return 1;
    tell("1\n");

    unsigned middle = c.height * 5 / 6;
    long started = now_ms();
    for (int frame = 0; !stopped; frame++) {
        unsigned bright = 256;
        if (back) {
            int step = frame < DARKEN_FRAMES ? frame + 1 : DARKEN_FRAMES;
            bright = 256 - (256 - DARKEST) * (unsigned)step / DARKEN_FRAMES;
            if (frame < DARKEN_FRAMES) lay(&c, 0, c.height, bright);
        }
        long ms = now_ms() - started;
        dots(&c, middle, bright, ms);
        struct pollfd ends[2] = {{.fd = c.holds ? c.program : -1, .events = POLLIN}, {.fd = STDIN_FILENO}};
        poll(ends, 2, FRAME_MS);
        if (ends[1].revents) break;
        if (ends[0].revents) {
            if (!let_go(&c)) return 1;
            tell("2\n");
        } else if (!c.holds && !still_up(&c)) {
            return 0; /* the next program has drawn */
        }
        if (ms > LONGEST_MS) break;
    }
    return 0;
}
