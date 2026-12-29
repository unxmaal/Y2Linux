/* An example with sound: a metronome that goes on ticking with the screen off. SPDX-License-Identifier: MIT */
#include "y2program.h"
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define RATE 44100
#define PART 441                     /* 10 ms */
static int beats = 100, volume;
static long at;                      /* frames since the last tick */

static void draw(y2_program *p, const y2_sound *sound, const char *note) {
    char text[32];
    y2_fill(p, 0, 0, y2_width(p), y2_height(p), 0x101418);
    y2_text(p, 24, 16, "Metronome", 0xffffff);
    snprintf(text, sizeof(text), "%d", beats);
    y2_text_sized(p, (y2_width(p) - y2_text_width(text, Y2_LARGE)) / 2, 110, text, sound ? 0x4fd1c5 : 0xffffff, Y2_LARGE);
    y2_text(p, (y2_width(p) - y2_text_width("beats a minute", Y2_NORMAL)) / 2, 170, "beats a minute", 0x8a949e);
    if (!note) { snprintf(text, sizeof(text), "Volume %d", volume); note = text; }
    y2_text(p, 24, y2_height(p) - 84, note, 0xffffff);
    y2_text_sized(p, 24, y2_height(p) - 40, "Select: start and stop    Previous, Next: volume", 0x8a949e, Y2_SMALL);
    y2_present(p);
}
/* As much as the output takes: a short falling tone at each beat. Whether it still plays. */
static bool play(y2_sound *sound) {
    int16_t part[PART];
    long period = 60L * RATE / beats;
    for (;;) {
        long now = at;
        for (int i = 0; i < PART; i++) {
            double t = (double)now / RATE;
            part[i] = (int16_t)(t < 0.05 ? 12000 * sin(2 * M_PI * 1200 * t) * (1 - t / 0.05) : 0);
            if (++now >= period) now = 0;
        }
        int took = y2_sound_write(sound, part, PART);
        if (took < 0) return false;
        at = (at + took) % period;
        if (took < PART) return true;
    }
}
int main(void) {
    y2_program *p = y2_open();
    if (!p) { perror("y2_open"); return 1; }
    char *saved = y2_load(p, "beats", NULL);
    if (saved && atoi(saved) >= 30 && atoi(saved) <= 240) beats = atoi(saved);
    free(saved);
    y2_sound *sound = NULL;
    const char *note = NULL;
    volume = y2_volume(p, 0);
    draw(p, sound, note);
    for (;;) {
        if (sound && !play(sound)) {     /* the headphones were pulled out */
            y2_sound_close(sound); sound = NULL; note = "Stopped.";
            draw(p, sound, note);
        }
        y2_event e = y2_wait(p, sound ? 40 : -1);
        if (e.kind == Y2_END) break;
        if (e.kind == Y2_PRESSED) {
            note = NULL;
            if (e.button == Y2_WHEEL_ON && beats < 240) beats++;
            if (e.button == Y2_WHEEL_BACK && beats > 30) beats--;
            if (e.button == Y2_NEXT) volume = y2_volume(p, 5);
            if (e.button == Y2_PREVIOUS) volume = y2_volume(p, -5);
            if (e.button == Y2_SELECT) {
                if (sound) { y2_sound_close(sound); sound = NULL; }
                else if (!(sound = y2_sound_open(p, RATE, 1))) note = strerror(errno);
                at = 0;
            }
        }
        if (e.kind == Y2_PRESSED || e.kind == Y2_REDRAW) draw(p, sound, note);
    }
    y2_sound_close(sound);
    char text[16];
    y2_save(p, "beats", text, (size_t)snprintf(text, sizeof(text), "%d", beats));
    y2_close(p);
    return 0;
}
