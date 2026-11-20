#include "borrowed_resources.h"
#include <stdlib.h>
#include <assert.h>
static int32_t live;
static Parent *context;
Parent *parent_new(int32_t value) {
    Parent *p = malloc(sizeof *p);
    assert(p);
    p->child.value = malloc(sizeof *p->child.value);
    assert(p->child.value);
    *p->child.value = value;
    ++live;
    return p;
}
void parent_free(Parent *p) { free(p->child.value); free(p); --live; }
int32_t parent_read(Parent *p) { return *p->child.value; }
void parent_reset(Parent *p, int32_t value) {
    free(p->child.value);
    p->child.value = malloc(sizeof *p->child.value);
    assert(p->child.value);
    *p->child.value = value;
}
const Child *parent_child(Parent *p) { return &p->child; }
Child parent_snapshot(Parent *p) { return p->child; }
const Child *child_same(const Child *p) { return p; }
int32_t child_read(const Child *p) { return *p->value; }
int32_t snapshot_read(Child p) { return *p.value; }
const Child *static_child(void) {
    static int32_t value = 42;
    static Child child = { &value };
    return &child;
}
int32_t parents_live(void) { return live; }
void context_enter(int32_t value) { assert(!context); if(value >= 0) context = parent_new(value); }
void context_leave(void) { if(context) parent_free(context); context = NULL; }
_Bool context_valid(void) { return context != NULL; }
Child context_child(void) { assert(context); return context->child; }
void visit_child(const Child *child, void (*probe)(void *), void *data) {
    probe(data);
    assert(child_read(child) == 42);
}
struct Keeper { const Child *child; };
Keeper *keeper_new(const Child *child) {
    Keeper *keeper = malloc(sizeof *keeper);
    assert(keeper);
    keeper->child = child;
    return keeper;
}
void keeper_free(Keeper *keeper) { free(keeper); }
int32_t keeper_read(Keeper *keeper) { return child_read(keeper->child); }
const Child *child_output(Parent *parent, int32_t *output) {
    *output = parent_read(parent);
    return parent_child(parent);
}
const Child *child_bytes(Parent *parent, uint8_t *output, int32_t count) {
    (void)output; (void)count;
    return parent_child(parent);
}
Child invalid_snapshot(void) { Child child = { NULL }; return child; }
_Bool snapshot_valid(Child child) { return child.value != NULL; }
