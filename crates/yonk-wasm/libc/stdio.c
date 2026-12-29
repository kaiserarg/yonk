// Minimal <stdio.h> for tree-sitter on wasm32-unknown-unknown. See README.md.
// Formatting covers %s %c %d %i %u %x %X %p %% with the l, ll and z length
// modifiers and a width; FILE output is discarded.
#include <stdio.h>
#include <string.h>

typedef struct {
  char *buf;
  size_t cap;
  size_t len;  // characters that would have been written
} Out;

static void put(Out *o, char c) {
  if (o->cap && o->len < o->cap - 1) o->buf[o->len] = c;
  o->len++;
}

static void put_num(Out *o, unsigned long long v, int neg, unsigned base, int upper, int width, char pad) {
  char tmp[24];
  int n = 0;
  const char *digits = upper ? "0123456789ABCDEF" : "0123456789abcdef";
  do {
    tmp[n++] = digits[v % base];
    v /= base;
  } while (v);
  if (neg) tmp[n++] = '-';
  for (int w = n; w < width; w++) put(o, pad);
  while (n) put(o, tmp[--n]);
}

int vsnprintf(char *restrict buf, size_t cap, const char *restrict fmt, va_list ap) {
  Out o = {buf, cap, 0};
  for (const char *p = fmt; *p; p++) {
    if (*p != '%') {
      put(&o, *p);
      continue;
    }
    p++;
    char pad = ' ';
    int width = 0, longs = 0, size_t_arg = 0;
    if (*p == '-' || *p == '+' || *p == ' ' || *p == '#') p++;
    if (*p == '0') pad = '0', p++;
    while (*p >= '0' && *p <= '9') width = width * 10 + (*p++ - '0');
    if (*p == '.') {
      p++;
      while (*p >= '0' && *p <= '9') p++;
    }
    while (*p == 'l') longs++, p++;
    if (*p == 'z') size_t_arg = 1, p++;
    switch (*p) {
      case '\0':
        p--;
        break;
      case '%':
        put(&o, '%');
        break;
      case 'c':
        put(&o, (char)va_arg(ap, int));
        break;
      case 's': {
        const char *s = va_arg(ap, const char *);
        if (!s) s = "(null)";
        for (int w = (int)strlen(s); w < width; w++) put(&o, ' ');
        while (*s) put(&o, *s++);
        break;
      }
      case 'd':
      case 'i': {
        long long v = longs >= 2 ? va_arg(ap, long long)
                    : longs == 1 ? va_arg(ap, long)
                    : size_t_arg ? (long long)va_arg(ap, size_t)
                                 : va_arg(ap, int);
        unsigned long long u = v < 0 ? 0ULL - (unsigned long long)v : (unsigned long long)v;
        put_num(&o, u, v < 0, 10, 0, width, pad);
        break;
      }
      case 'u':
      case 'x':
      case 'X': {
        unsigned long long v = longs >= 2 ? va_arg(ap, unsigned long long)
                             : longs == 1 ? va_arg(ap, unsigned long)
                             : size_t_arg ? va_arg(ap, size_t)
                                          : va_arg(ap, unsigned int);
        put_num(&o, v, 0, *p == 'u' ? 10 : 16, *p == 'X', width, pad);
        break;
      }
      case 'p':
        put(&o, '0');
        put(&o, 'x');
        put_num(&o, (unsigned long long)(size_t)va_arg(ap, void *), 0, 16, 0, 0, ' ');
        break;
      default:
        put(&o, '%');
        put(&o, *p);
        break;
    }
  }
  if (cap) buf[o.len < cap ? o.len : cap - 1] = '\0';
  return (int)o.len;
}

int snprintf(char *restrict buf, size_t cap, const char *restrict fmt, ...) {
  va_list ap;
  va_start(ap, fmt);
  int n = vsnprintf(buf, cap, fmt, ap);
  va_end(ap);
  return n;
}

int fclose(FILE *stream) { (void)stream; return 0; }
int fputc(int c, FILE *stream) { (void)stream; return c; }
int fputs(const char *restrict s, FILE *restrict stream) { (void)s; (void)stream; return 0; }
size_t fwrite(const void *restrict b, size_t size, size_t n, FILE *restrict stream) {
  (void)b; (void)stream;
  return size * n;
}
int fprintf(FILE *restrict stream, const char *restrict fmt, ...) { (void)stream; (void)fmt; return 0; }
FILE *fdopen(int fd, const char *mode) { (void)fd; (void)mode; return NULL; }
