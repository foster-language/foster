#define LIB_ANSWER (FIRST + 41)
#include <stdbool.h>
typedef struct Sample { int tag, value; } Sample;
typedef union NativeSample {
    int tag;
    struct { int tag, number; } first;
    struct { int tag, ignored, number; } second;
} NativeSample;
enum SampleTag { FIRST = 1, SECOND = 2 };
bool read_sample(NativeSample *out, int mode);
bool sum_samples(const Sample *items, int count, int *total);
bool require_sample(NativeSample *out, int mode);

typedef struct Widget Widget;
Widget *widget_new(void);
void widget_drop(Widget *widget);
int lib_twice(int value);
int lib_skip(int value);
int lib_pointer(int *value);
int lib_width(Widget *widget);
const char *lib_caption(Widget *widget, int missing);
const char *lib_name(int missing);

typedef struct LibNested { Sample sample; } LibNested;
typedef struct Ignored { int unused; } Ignored;
