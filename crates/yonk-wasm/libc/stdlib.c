// Minimal <stdlib.h>, <wctype.h> and <ctype.h> for tree-sitter on
// wasm32-unknown-unknown. See README.md.
#include <ctype.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wctype.h>

// ---- allocator ------------------------------------------------------------
//
// Blocks are power-of-two sized, from 16 bytes up, with a 16-byte header that
// records the size class, so data stays 16-byte aligned. Freed blocks go on
// their class's free list and are reused; memory comes from memory.grow and,
// as wasm memory cannot shrink, is never returned. Rust's allocator also
// grows the same memory; each one only ever uses pages it grew itself.

#define PAGE 0x10000u
#define HEADER 16u
#define MIN_CLASS 4u   // 16 bytes
#define MAX_CLASS 31u  // 2 GiB

typedef struct Block {
  uint32_t cls;
  struct Block *next_free;
} Block;

static Block *free_lists[MAX_CLASS + 1];
static uintptr_t arena = 0;      // next free byte
static uintptr_t arena_end = 0;  // end of the pages this allocator owns

static uint32_t class_for(size_t size) {
  uint32_t cls = MIN_CLASS;
  while (cls < MAX_CLASS && ((size_t)1 << cls) < size) cls++;
  return cls;
}

static Block *grab(size_t total) {
  if (arena_end - arena < total) {
    size_t pages = (total + PAGE - 1) / PAGE;
    size_t old = __builtin_wasm_memory_grow(0, pages);
    if (old == SIZE_MAX) return NULL;
    uintptr_t start = (uintptr_t)old * PAGE;
    if (start != arena_end) arena = start;  // someone else grew in between
    arena_end = start + pages * PAGE;
  }
  Block *b = (Block *)arena;
  arena += total;
  return b;
}

void *malloc(size_t size) {
  if (size == 0) size = 1;
  if (size > ((size_t)1 << MAX_CLASS)) return NULL;
  uint32_t cls = class_for(size);
  Block *b = free_lists[cls];
  if (b) {
    free_lists[cls] = b->next_free;
  } else {
    b = grab(HEADER + ((size_t)1 << cls));
    if (!b) return NULL;
    b->cls = cls;
  }
  return (char *)b + HEADER;
}

void free(void *ptr) {
  if (!ptr) return;
  Block *b = (Block *)((char *)ptr - HEADER);
  b->next_free = free_lists[b->cls];
  free_lists[b->cls] = b;
}

void *calloc(size_t count, size_t size) {
  if (size && count > SIZE_MAX / size) return NULL;
  size_t n = count * size;
  void *p = malloc(n);
  if (p) memset(p, 0, n ? n : 1);
  return p;
}

void *realloc(void *ptr, size_t size) {
  if (!ptr) return malloc(size);
  if (size == 0) {
    free(ptr);
    return NULL;
  }
  Block *b = (Block *)((char *)ptr - HEADER);
  size_t cap = (size_t)1 << b->cls;
  if (size <= cap) return ptr;
  void *p = malloc(size);
  if (!p) return NULL;
  memcpy(p, ptr, cap);
  free(ptr);
  return p;
}

__attribute__((noreturn)) void abort(void) { __builtin_trap(); }

// ---- character classes ----------------------------------------------------

static int in(wint_t c, wint_t lo, wint_t hi) { return c >= lo && c <= hi; }

int iswspace(wint_t c) {
  if (c < 0x80) return c == ' ' || in(c, '\t', '\r');
  return c == 0x85 || c == 0x1680 || in(c, 0x2000, 0x2006) || in(c, 0x2008, 0x200a) ||
         c == 0x2028 || c == 0x2029 || c == 0x205f || c == 0x3000;
}

int iswpunct(wint_t c) {
  if (c < 0x80) return in(c, 0x21, 0x2f) || in(c, 0x3a, 0x40) || in(c, 0x5b, 0x60) || in(c, 0x7b, 0x7e);
  return in(c, 0xa1, 0xbf) || c == 0xd7 || c == 0xf7 || in(c, 0x2010, 0x2027) ||
         in(c, 0x2030, 0x205e) || in(c, 0x3001, 0x3003) || in(c, 0x3008, 0x3011);
}

int iswdigit(wint_t c) { return in(c, '0', '9'); }
int iswxdigit(wint_t c) { return in(c, '0', '9') || in(c, 'a', 'f') || in(c, 'A', 'F'); }
int iswlower(wint_t c) { return c < 0x80 ? in(c, 'a', 'z') : (c >= 0xdf && c <= 0xff && c != 0xf7); }
int iswupper(wint_t c) { return c < 0x80 ? in(c, 'A', 'Z') : (in(c, 0xc0, 0xde) && c != 0xd7); }
int iswblank(wint_t c) { return c == ' ' || c == '\t' || c == 0x1680 || in(c, 0x2000, 0x2006) || in(c, 0x2008, 0x200a) || c == 0x205f || c == 0x3000; }

int iswalpha(wint_t c) {
  if (c < 0x80) return in(c, 'a', 'z') || in(c, 'A', 'Z');
  if (c < 0xa0 || c > 0x10ffff) return 0;
  if (in(c, 0xd800, 0xdfff) || in(c, 0xe000, 0xf8ff)) return 0;  // surrogates, private use
  if (iswspace(c) || iswpunct(c) || c == 0xa0 || c == 0x2007 || c == 0x202f) return 0;
  return 1;
}

int iswalnum(wint_t c) { return iswalpha(c) || iswdigit(c); }

wint_t towlower(wint_t c) {
  if (in(c, 'A', 'Z') || (in(c, 0xc0, 0xde) && c != 0xd7)) return c + 32;
  return c;
}

wint_t towupper(wint_t c) {
  if (in(c, 'a', 'z') || (in(c, 0xe0, 0xfe) && c != 0xf7)) return c - 32;
  return c;
}

int isblank(int c) { return c == ' ' || c == '\t'; }
