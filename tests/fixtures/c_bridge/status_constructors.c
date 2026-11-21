#include "status_constructors.h"
#include <stdlib.h>
#include <assert.h>
struct StatusOwner { int32_t value; const uint8_t *data; int32_t size; void (*callback)(void *); void *context; };
static int32_t live, destroyed;
static StatusOwner *make(int32_t mode) {
    StatusOwner *owner = calloc(1, sizeof *owner);
    assert(owner);
    owner->value = mode == 4 ? -1 : 42;
    ++live;
    return owner;
}
int32_t status_checked(int32_t code, int32_t *out) {
    *out = 42;
    return code;
}
int32_t status_open(int32_t mode, StatusOwner **out, int32_t *metadata) {
    assert(*out == NULL);
    *metadata = 17;
    if (mode == 1) return -7;
    if (mode == 3) return 0;
    *out = make(mode);
    return mode == 2 ? -13 : 0;
}
_Bool status_box(StatusValue *out, int32_t mode) {
    assert(out->owner == NULL);
    if (mode == 1) return 0;
    out->owner = make(mode);
    return mode != 2;
}
int32_t status_discard(int32_t mode, StatusOwner **out) {
    *out = make(mode);
    if (mode) { status_destroy(*out); return -7; }
    return 0;
}
int32_t status_retained(const uint8_t *data, int32_t size, StatusOwner **out, int32_t mode, int32_t *metadata) {
    int32_t result = status_open(mode, out, metadata);
    if (*out) { (*out)->data = data; (*out)->size = size; }
    return result;
}
int32_t status_bytes(StatusOwner **out, uint8_t *data, int32_t size) {
    (void)data; (void)size;
    *out = make(0);
    return 0;
}
int32_t status_view(StatusOwner *owner, const StatusOwner **out) { *out = owner; return 0; }
int32_t status_subscribe(StatusOwner **out, void (*callback)(void *), void *context, int32_t mode) {
    *out = make(0);
    (*out)->callback = callback;
    (*out)->context = context;
    callback(context);
    return mode ? -7 : 0;
}
void status_destroy(StatusOwner *owner) {
    if (owner->size) assert(owner->data && owner->data[0] == 42);
    if (owner->callback) owner->callback(owner->context);
    free(owner); --live; ++destroyed;
}
void status_value_destroy(StatusValue value) { if (value.owner) status_destroy(value.owner); }
_Bool status_valid(StatusOwner *owner) { return owner && owner->value >= 0; }
_Bool status_value_valid(StatusValue value) { return status_valid(value.owner); }
int32_t status_read(StatusOwner *owner) { return owner->size ? owner->data[0] : owner->value; }
int32_t status_value_read(StatusValue value) { return status_read(value.owner); }
int32_t status_view_read(const StatusOwner *owner) { return owner->value; }
int32_t status_live(void) { return live; }
int32_t status_destroyed(void) { return destroyed; }
static int32_t aliases_destroyed;
_Bool status_alias_box(StatusValue *out, int32_t mode) { return status_box(out, mode); }
void status_alias_destroy(StatusValue value) { ++aliases_destroyed; status_value_destroy(value); }
int32_t status_alias_count(void) { return aliases_destroyed; }
