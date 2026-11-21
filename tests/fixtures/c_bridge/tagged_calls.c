#include "tagged_calls.h"
bool read_sample(NativeSample *out, int mode) {
    if (mode == FIRST) { out->first.tag = FIRST; out->first.number = 17; }
    else if (mode == SECOND) { out->second.tag = SECOND; out->second.number = 42; }
    else out->tag = 9;
    return mode >= 0;
}
bool sum_samples(const Sample *items, int count, int *total) {
    *total = 0;
    for (int i = 0; i < count; ++i) *total += items[i].value;
    return count > 0;
}
bool require_sample(NativeSample *out, int mode) { return read_sample(out, mode); }
