// Minimal <string.h> for tree-sitter on wasm32-unknown-unknown. See README.md.
#include <string.h>

void *memchr(const void *src, int c, size_t n) {
  const unsigned char *s = src;
  for (; n; n--, s++)
    if (*s == (unsigned char)c) return (void *)s;
  return NULL;
}

int memcmp(const void *lhs, const void *rhs, size_t n) {
  const unsigned char *l = lhs, *r = rhs;
  for (; n; n--, l++, r++)
    if (*l != *r) return *l - *r;
  return 0;
}

void *memcpy(void *restrict dst, const void *restrict src, size_t n) {
  unsigned char *d = dst;
  const unsigned char *s = src;
  while (n--) *d++ = *s++;
  return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
  unsigned char *d = dst;
  const unsigned char *s = src;
  if (d < s) {
    while (n--) *d++ = *s++;
  } else if (d > s) {
    d += n;
    s += n;
    while (n--) *--d = *--s;
  }
  return dst;
}

void *memset(void *dst, int c, size_t n) {
  unsigned char *d = dst;
  while (n--) *d++ = (unsigned char)c;
  return dst;
}

size_t strlen(const char *s) {
  const char *p = s;
  while (*p) p++;
  return (size_t)(p - s);
}

char *strchr(const char *s, int c) {
  for (;; s++) {
    if (*s == (char)c) return (char *)s;
    if (!*s) return NULL;
  }
}

int strcmp(const char *l, const char *r) {
  while (*l && *l == *r) l++, r++;
  return *(const unsigned char *)l - *(const unsigned char *)r;
}

int strncmp(const char *l, const char *r, size_t n) {
  for (; n; n--, l++, r++) {
    if (*l != *r) return *(const unsigned char *)l - *(const unsigned char *)r;
    if (!*l) break;
  }
  return 0;
}

char *strncpy(char *restrict dst, const char *restrict src, size_t n) {
  size_t i = 0;
  for (; i < n && src[i]; i++) dst[i] = src[i];
  for (; i < n; i++) dst[i] = '\0';
  return dst;
}

char *strncat(char *restrict dst, const char *restrict src, size_t n) {
  char *d = dst + strlen(dst);
  while (n-- && *src) *d++ = *src++;
  *d = '\0';
  return dst;
}
