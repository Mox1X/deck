#include <stdio.h>
#include <stdlib.h>
#include "cavacore.h"
void *deck_dsp_new(void) {
    struct cava_plan *p = cava_init(128, 48000, 1, 1, 0.77, 50, 10000, CAVA_SCALING_LINEAR);
    if (p && p->status) { free(p); return NULL; }
    return p;
}
void deck_dsp_process(void *p, double *input, int count, double *output) {
    cava_execute(input, count, output, p);
}
void deck_dsp_free(void *p) { if (p) { cava_destroy(p); free(p); } }
