#include <stdint.h>
#include <stddef.h>
typedef struct ArrayRecord { int32_t id; double values[2]; } ArrayRecord;
typedef struct ArrayTiny { uint8_t a, b; } ArrayTiny;
typedef struct ArrayAligned { _Alignas(128) uint8_t value; } ArrayAligned;
typedef enum ArrayMode { ARRAY_NEGATIVE=-1, ARRAY_ANSWER=42 } ArrayMode;
int32_t *array_ints(int32_t *count);
const int32_t *array_const_owned(int32_t *count);
float *array_floats(uint32_t *count);
uint8_t *array_octets(size_t *count);
char *array_chars(int32_t *count);
ArrayMode *array_modes(int32_t *count);
ArrayRecord *array_records(size_t *count);
const double *array_borrowed(int32_t *count);
void array_change_borrowed(void);
int32_t *array_with_output(int32_t *marker, int32_t *count);
int32_t *array_empty(int32_t *count);
int32_t *array_allocated_empty(int32_t *count);
int32_t *array_bad(int32_t mode, const ArrayRecord *input, int32_t inputCount, int32_t *count);
ArrayTiny *array_wire_overflow(size_t *count);
ArrayAligned *array_native_overflow(size_t *count);
int32_t *array_huge_count(size_t *count);
void array_release(void *data);
void array_release_const(const int32_t *data);
void array_release_aligned(ArrayAligned *data);
int32_t array_releases(void);
