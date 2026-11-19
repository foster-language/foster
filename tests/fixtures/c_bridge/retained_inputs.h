#include <stdint.h>
typedef struct Cell { uint8_t tag; float values[2]; } Cell;
typedef struct Store Store;
typedef struct Box { Store *store; } Box;
Store *store_new(const uint8_t *, int32_t, const Cell *, int32_t, int32_t, int32_t *, int32_t *, uint8_t *, int32_t);
_Bool store_valid(Store *);
void store_destroy(Store *);
int store_close(Store *);
int32_t store_read(Store *);
Box store_take(Store *, int32_t *);
void box_destroy(Box);
int32_t box_read(Box);
int32_t stores_live(void);
int32_t stores_destroyed(void);
typedef struct Subscription Subscription;
Subscription *notice_new(const uint8_t *, int32_t, void (*)(int32_t,void *), void *, int32_t *);
void notice_destroy(Subscription *);
int32_t notice_read(Subscription *);
