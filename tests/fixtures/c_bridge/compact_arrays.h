#include <stdint.h>
#include <stdbool.h>
typedef struct CompactLarge { int32_t head; int32_t items[4096]; int32_t tail; } CompactLarge;
typedef struct CompactCell { unsigned char tag; float values[2][3]; } CompactCell;
typedef struct CompactNested { int32_t head; CompactCell cells[3]; int32_t tail; } CompactNested;
typedef CompactLarge (*CompactTransform)(CompactLarge,void *);
CompactLarge compact_large(CompactLarge data);
void compact_inout(CompactLarge *data);
CompactNested compact_nested(CompactNested data);
bool compact_callback(CompactTransform transform,void *context);
int32_t compact_calls(void);
