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

#include <stdlib.h>
struct Widget { int width; };
Widget *widget_new(void) {
    Widget *widget = malloc(sizeof(*widget));
    if (widget) widget->width = 42;
    return widget;
}
void widget_drop(Widget *widget) { free(widget); }
int lib_twice(int value) { return value * 2; }
int lib_skip(int value) { return value; }
int lib_pointer(int *value) { return *value; }
int lib_width(Widget *widget) { return widget->width; }
const char *lib_caption(Widget *widget, int missing) {
    return missing || !widget ? NULL : "caption";
}
const char *lib_name(int missing) { return missing ? NULL : "widget"; }
