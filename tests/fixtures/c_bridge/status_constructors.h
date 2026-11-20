#include <stdint.h>
typedef struct StatusOwner StatusOwner;
typedef struct StatusValue { StatusOwner *owner; } StatusValue;
int32_t status_open(int32_t, StatusOwner **, int32_t *);
_Bool status_box(StatusValue *, int32_t);
int32_t status_discard(int32_t, StatusOwner **);
int32_t status_retained(const uint8_t *, int32_t, StatusOwner **, int32_t, int32_t *);
int32_t status_bytes(StatusOwner **, uint8_t *, int32_t);
int32_t status_view(StatusOwner *, const StatusOwner **);
int32_t status_subscribe(StatusOwner **, void (*)(void *), void *, int32_t);
void status_destroy(StatusOwner *);
void status_value_destroy(StatusValue);
_Bool status_valid(StatusOwner *);
_Bool status_value_valid(StatusValue);
int32_t status_read(StatusOwner *);
int32_t status_value_read(StatusValue);
int32_t status_view_read(const StatusOwner *);
int32_t status_live(void);
int32_t status_destroyed(void);
