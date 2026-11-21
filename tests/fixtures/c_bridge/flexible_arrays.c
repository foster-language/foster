#include "flexible_arrays.h"
#include <stdlib.h>
#include <string.h>
#include <assert.h>
static int calls, releases, texts, parts;
static int32_t *ints(int n,int base) { assert(n>=0 && n<100); int32_t *p=malloc((n?n:1)*sizeof *p); assert(p); for(int i=0;i<n;i++) p[i]=base+i; calls++; return p; }
int32_t *array_middle(int32_t seed,int32_t *n,int32_t bias) { *n=3; return ints(3,seed+bias); }
int32_t *array_sized(int32_t n) { return ints(n,40); }
int32_t *array_shape(Shape shape) { return ints(shape.width*shape.height,40); }
void free_ints(int32_t *p,int32_t n) { assert(n>=0 && n<100); free(p); releases++; }
static char *text(const char *s) { size_t n=strlen(s)+1; char *p=malloc(n); assert(p); memcpy(p,s,n); return p; }
char **strings_load(int32_t *n,int32_t mode) {
    *n=3; char **p=calloc(3,sizeof *p); assert(p);
    p[0]=text("caf\xc3\xa9"); p[1]=text(""); p[2]=text("*");
    if(mode==1) p[0][0]=(char)0xff;
    if(mode==2) { free(p[1]); p[1]=NULL; }
    if(mode==3) { free(p[0]); p[0]=text("unterminated within bound"); }
    calls++; return p;
}
void strings_free(char **p,int32_t n) { for(int i=0;i<n;i++) free(p[i]); free(p); texts++; }
char *strings_join(char **v,int32_t n) {
    size_t size=1; for(int i=0;i<n;i++) size+=strlen(v[i])+1;
    char *p=calloc(size,1); assert(p);
    for(int i=0;i<n;i++) { if(i) strcat(p,"|"); strcat(p,v[i]); }
    calls++; return p;
}
char *strings_join_const(const char **v,int32_t n) { return strings_join((char **)v,n); }
void text_free(char *s) { free(s); texts++; }
Blob blob_new(int32_t w,int32_t h) { return (Blob){w,h,ints(w*h,40)}; }
void blob_free(Blob b) { free_ints(b.pixels,b.width*b.height); }
Part part_clone(Part p) { Part result={malloc(sizeof(int32_t))}; assert(result.value); *result.value=*p.value; parts++; return result; }
void part_free(Part p) { free(p.value); parts--; }
int32_t part_read(Part p) { return *p.value; }
Child *children_load(int32_t *n,int32_t base) {
    *n=base==0 ? 0 : 2; Child *p=calloc(*n ? *n : 1,sizeof *p); assert(p);
    for(int i=0;i<*n;i++) { int32_t value=base+i; p[i].value=value; p[i].part=part_clone((Part){&value}); p[i].meta=(Metadata){value,0.5f}; p[i].label=text(i ? "second" : "first"); }
    calls++; return p;
}
void children_free(Child *p,int32_t n) { for(int i=0;i<n;i++) { part_free(p[i].part); free(p[i].label); } free(p); releases++; }
int32_t child_sum(Child p) { calls++; return p.value+*p.part.value; }
int32_t array_calls(void) { return calls; }
int32_t array_releases(void) { return releases; }
int32_t strings_releases(void) { return texts; }
int32_t owned_parts(void) { return parts; }
int32_t sum_shaped(Shape s,const int32_t *p) { int sum=0; for(int i=0;i<s.width*s.height;i++) sum+=p[i]; calls++; return sum; }
int32_t strings_counted(int32_t n,const char **p) { int size=0; for(int i=0;i<n;i++) size+=(int)strlen(p[i]); calls++; return size; }
InlineData inline_new(void) { return (InlineData){3,{40,41,42},{'o','k',0,0}}; }
uint32_t *fixed_words(uint8_t *input, int32_t count) {
    static uint32_t words[2];
    assert(count == 1);
    words[0] = input[0];
    words[1] = ++input[0];
    return words;
}
char *static_text(void) { static char text[] = "test"; return text; }
int32_t *integer_values(int32_t count) {
    int32_t *items = calloc(count, sizeof *items);
    if (items && count) items[0] = 42;
    return items;
}
void release_values(int32_t *items) { free(items); }
Metadata *metadata_list(int32_t *count) {
    Metadata *items = malloc(sizeof *items);
    assert(items);
    *items = (Metadata){42, 0.5f};
    *count = 1;
    return items;
}
void metadata_list_free(Metadata *items) { free(items); }
_Bool blob_visible(Blob blob) { return blob.height > 1; }
Shape shape_lookup(int32_t width) { calls++; return (Shape){width, 2}; }
Part *parts_new(int32_t *count) {
    Part *items=calloc(2,sizeof *items);
    assert(items);
    for(int32_t i=0;i<2;i++) items[i]=part_clone((Part){&i});
    *count=2;
    return items;
}
void parts_storage_free(Part *items) { free(items); }
_Bool part_valid(Part part) { return part.value != NULL; }
char **borrowed_strings(int32_t mode,int32_t *count) {
    static char first[2], *items[2];
    first[0]=mode ? 'b' : 'a';
    items[0]=first;
    items[1]=mode==2 ? NULL : "last";
    *count=2;
    return items;
}
_Bool pair_allowed(int32_t mode) { return mode >= 0; }
Part pair_build(int32_t mode, Part *second) {
    assert(mode >= 0);
    calls++;
    if(mode != 1) *second=part_clone((Part){&mode});
    return mode == 2 ? (Part){0} : part_clone((Part){&mode});
}
int32_t optional_shapes(const Shape *first, const Shape *second) {
    calls++;
    return (first ? first->width : 10) + (second ? second->height : 20);
}
int32_t *enumerated_ids(int32_t mode, int32_t *count) {
    *count = mode == 1 ? 2 : 0;
    if (mode < 0) return NULL;
    int32_t *items = calloc(2,sizeof *items);
    assert(items);
    items[0]=23;
    items[1]=42;
    return items;
}
void release_ids(int32_t *items) { assert(items); releases++; free(items); }
