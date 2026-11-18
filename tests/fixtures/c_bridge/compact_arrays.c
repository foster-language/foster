#include "compact_arrays.h"
static int32_t calls;
CompactLarge compact_large(CompactLarge data) { ++calls; data.items[4095]+=42; return data; }
void compact_inout(CompactLarge *data) { ++calls; data->items[4095]=42; }
CompactNested compact_nested(CompactNested data) { ++calls; data.cells[2].values[1][2]+=0.5f; data.cells[1].tag=255; return data; }
bool compact_callback(CompactTransform transform,void *context) {
    CompactLarge data={.head=11,.tail=99}; for(int i=0;i<4096;++i) data.items[i]=i;
    CompactLarge reply=transform(data,context);
    return reply.head==11 && reply.tail==99 && reply.items[0]==0 && reply.items[4095]==42;
}
int32_t compact_calls(void) { return calls; }
