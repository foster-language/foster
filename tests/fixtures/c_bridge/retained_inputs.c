#include "retained_inputs.h"
#include <stdlib.h>
#include <assert.h>
struct Store { const uint8_t *bytes; const Cell *cells; int32_t n, count, expected, mode, attempts; };
static int live, destroyed;
Store *store_new(const uint8_t *bytes, int32_t n, const Cell *cells, int32_t count, int32_t mode, int32_t *metadata, int32_t *updated, uint8_t *out, int32_t size) {
    if(mode==1) return NULL;
    Store *s=calloc(1,sizeof *s); assert(s);
    *s=(Store){bytes,cells,n,count,0,mode,0};
    for(int i=0;i<n;i++) s->expected+=bytes[i];
    for(int i=0;i<count;i++) s->expected+=cells[i].tag+(int)cells[i].values[0]+(int)cells[i].values[1];
    *metadata=s->expected; *updated+=s->expected;
    for(int i=0;i<size;i++) out[i]=(uint8_t)(i+40);
    live++; return s;
}
_Bool store_valid(Store *s) { return s->mode!=2; }
int32_t store_read(Store *s) {
    int total=0;
    for(int i=0;i<s->n;i++) total+=s->bytes[i];
    for(int i=0;i<s->count;i++) total+=s->cells[i].tag+(int)s->cells[i].values[0]+(int)s->cells[i].values[1];
    assert(total==s->expected); return total;
}
void store_destroy(Store *s) { assert(store_read(s)==s->expected); live--; destroyed++; free(s); }
int store_close(Store *s) { if(s->attempts++==0) return 7; store_destroy(s); return 0; }
Box store_take(Store *s, int32_t *metadata) { *metadata=store_read(s); return (Box){s}; }
void box_destroy(Box b) { store_destroy(b.store); }
int32_t box_read(Box b) { return store_read(b.store); }
int32_t stores_live(void) { return live; }
int32_t stores_destroyed(void) { return destroyed; }
struct Subscription { const uint8_t *bytes; int32_t n; void (*callback)(int32_t,void *); void *context; };
Subscription *notice_new(const uint8_t *bytes, int32_t n, void (*callback)(int32_t,void *), void *context, int32_t *out) {
    Subscription *s=malloc(sizeof *s); assert(s);
    *s=(Subscription){bytes,n,callback,context}; *out=n; live++;
    callback(n,context); return s;
}
void notice_destroy(Subscription *s) { if(s->n) assert(s->bytes[0]==42); live--; destroyed++; free(s); }
int32_t notice_read(Subscription *s) { s->callback(s->n,s->context); return s->n ? s->bytes[0] : 0; }
