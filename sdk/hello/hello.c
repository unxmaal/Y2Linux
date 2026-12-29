/* The smallest complete app: a number the wheel turns. y2app new copies it to start your own.
 * SPDX-License-Identifier: MIT */
#include "y2program.h"
#include <stdio.h>

static void draw(y2_program *p, int number) {
    char text[32];
    snprintf(text, sizeof(text), "%d", number);
    y2_fill(p, 0, 0, y2_width(p), y2_height(p), 0x101418);
    y2_text(p, 32, 40, "Hello from Y2Linux", 0xffffff);
    y2_text(p, 32, 110, text, 0x4fd1c5);
    y2_text_sized(p, 32, y2_height(p) - 50, "Turn the wheel. Hold Back to leave.", 0x8a949e, Y2_SMALL);
    y2_present(p);
}
int main(void) {
    y2_program *p = y2_open();
    if (!p) { perror("y2_open"); return 1; }
    int number = 0;
    draw(p, number);
    for (;;) {
        y2_event e = y2_wait(p, -1);
        if (e.kind == Y2_END) break;
        if (e.kind == Y2_PRESSED && e.button == Y2_WHEEL_ON) number++;
        if (e.kind == Y2_PRESSED && e.button == Y2_WHEEL_BACK) number--;
        if (e.kind == Y2_PRESSED || e.kind == Y2_REDRAW) draw(p, number);
    }
    y2_close(p);
    return 0;
}
