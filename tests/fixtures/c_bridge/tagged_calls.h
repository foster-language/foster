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
