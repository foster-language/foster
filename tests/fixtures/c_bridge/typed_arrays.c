#include "typed_arrays.h"
#include <stdlib.h>
#include <string.h>
#include <malloc.h>
static int32_t releases;
static double borrowed[]={20.0,22.0};
static void *copy_array(const void *data,size_t bytes) { void *copy=malloc(bytes); if(copy) memcpy(copy,data,bytes); return copy; }
int32_t *array_ints(int32_t *count) { const int32_t data[]={-20,0,42}; *count=3; return copy_array(data,sizeof data); }
const int32_t *array_const_owned(int32_t *count) { const int32_t data[]={42}; *count=1; return copy_array(data,sizeof data); }
float *array_floats(uint32_t *count) { const float data[]={0.25f,-0.5f,42.0f}; *count=3; return copy_array(data,sizeof data); }
uint8_t *array_octets(size_t *count) { const uint8_t data[]={0,42,255}; *count=3; return copy_array(data,sizeof data); }
char *array_chars(int32_t *count) { const unsigned char data[]={0,128,255}; *count=3; return copy_array(data,sizeof data); }
ArrayMode *array_modes(int32_t *count) { const ArrayMode data[]={ARRAY_NEGATIVE,ARRAY_ANSWER}; *count=2; return copy_array(data,sizeof data); }
ArrayRecord *array_records(size_t *count) { const ArrayRecord data[]={{7,{20.0,22.0}},{42,{-1.0,0.5}}}; *count=2; return copy_array(data,sizeof data); }
const double *array_borrowed(int32_t *count) { *count=2; return borrowed; }
void array_change_borrowed(void) { borrowed[0]=42.0; borrowed[1]=0.0; }
int32_t *array_with_output(int32_t *marker,int32_t *count) { *marker=42; return array_ints(count); }
int32_t *array_empty(int32_t *count) { *count=0; return NULL; }
int32_t *array_allocated_empty(int32_t *count) { *count=0; return malloc(1); }
int32_t *array_bad(int32_t mode,const ArrayRecord *input,int32_t inputCount,int32_t *count) {
    (void)input; (void)inputCount;
    *count=mode==0 ? -1 : mode==1 ? INT32_MAX : 1;
    return mode==2 ? NULL : malloc(sizeof(int32_t));
}
ArrayTiny *array_wire_overflow(size_t *count) { *count=1048576; return malloc(sizeof(ArrayTiny)); }
ArrayAligned *array_native_overflow(size_t *count) { *count=200000; return _aligned_malloc(sizeof(ArrayAligned),128); }
int32_t *array_huge_count(size_t *count) { *count=SIZE_MAX; return malloc(sizeof(int32_t)); }
void array_release(void *data) { ++releases; free(data); }
void array_release_const(const int32_t *data) { array_release((void *)data); }
void array_release_aligned(ArrayAligned *data) { ++releases; _aligned_free(data); }
int32_t array_releases(void) { return releases; }
