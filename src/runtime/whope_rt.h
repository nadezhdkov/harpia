/* whope runtime, roadmap phase 2.
 *
 * Pasted at the top of every generated C file, so a program is one
 * translation unit with no library to link besides libc and libm.
 *
 * Strings are immutable (pointer, length, count) triples. Memory is counted:
 * objects, strings, lists and maps are freed when the last value using them
 * goes away (see Memory below and decision 0007).
 */
/* clock_gettime, nanosleep, opendir and mkdir are POSIX; -std=c11 hides them otherwise. */
#if !defined(_WIN32) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include <inttypes.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    const char *ptr;
    int64_t len;
    int64_t *rc; /* the count of the buffer holding the bytes; NULL for a literal */
} wh_str;

#define WH_STR(text) ((wh_str){(text), sizeof(text) - 1, NULL})

/* ---- Errors ---------------------------------------------------------- */

static void wh_panic(const char *message) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", message);
    /* At once, without the exit handlers: nothing is released on the way out. */
    _Exit(101);
}

/* A failed `assert` or `assert_eq`: the message says what and where. */
static void wh_assert_failed(wh_str message) {
    fflush(stdout);
    fprintf(stderr, "assertion failed: %.*s\n", (int)message.len, message.ptr);
    _Exit(101);
}

static void *wh_alloc(size_t size) {
    void *memory = malloc(size ? size : 1);
    if (!memory) wh_panic("out of memory");
    return memory;
}

/* ---- Memory ----------------------------------------------------------------
 * Strings, lists and maps keep their contents in counted buffers: a header
 * with the count, then the data. Each value that keeps a buffer holds one
 * count; the last one to let go frees it (and, for lists and maps, releases
 * what they hold first; the compiler writes those functions). String literals
 * have no buffer and are never freed. A list or map is only changed through
 * the variable that owns it, so its buffer then has a count of one. */

typedef struct {
    int64_t rc;
    int64_t wipe; /* bytes to overwrite when the buffer is freed (a secret), else 0; keeps the data 16-byte aligned */
} wh_hdr;

static void *wh_block(size_t size) {
    wh_hdr *h = wh_alloc(sizeof(wh_hdr) + size);
    h->rc = 1;
    h->wipe = 0;
    return h + 1;
}

/* Overwrites memory in a way the C compiler may not remove. */
static void wh_wipe(void *p, size_t n) {
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

static wh_hdr *wh_hdr_of(void *data) { return (wh_hdr *)data - 1; }

static void wh_block_free(void *data) {
    if (data) free(wh_hdr_of(data));
}

/* A buffer about to change must not be seen by any other value. */
static void wh_unique(void *data) {
    if (data && wh_hdr_of(data)->rc != 1) wh_panic("internal error: a shared buffer was changed");
}

static void wh_str_retain(wh_str s) {
    if (s.rc) ++*s.rc;
}

static void wh_str_release(wh_str s) {
    if (s.rc && --*s.rc == 0) {
        wh_hdr *h = (wh_hdr *)s.rc; /* the count is the first field of the header */
        if (h->wipe) wh_wipe(h + 1, (size_t)h->wipe);
        free(h);
    }
}

/* A new string of `len` bytes, to be filled in; its one count goes to the caller. */
static wh_str wh_str_new(size_t len) {
    if (len == 0) return WH_STR("");
    char *data = wh_block(len);
    return (wh_str){data, (int64_t)len, &wh_hdr_of(data)->rc};
}

/* `len` bytes of `s` from byte `at`, sharing its buffer. */
static wh_str wh_str_view(wh_str s, int64_t at, int64_t len) {
    if (len == 0) return WH_STR("");
    wh_str_retain(s);
    return (wh_str){s.ptr + at, len, s.rc};
}

static wh_str wh_copy(const char *text, size_t len) {
    wh_str r = wh_str_new(len);
    if (len) memcpy((char *)r.ptr, text, len);
    return r;
}

/* A string lent to C: a copy with a NUL after the text, owned by the caller (it is released like any string). */
static wh_str wh_lend_cstr(wh_str s) {
    wh_str r = wh_str_new((size_t)s.len + 1);
    if (s.len) memcpy((char *)r.ptr, s.ptr, (size_t)s.len);
    ((char *)r.ptr)[s.len] = '\0';
    r.len = s.len;
    return r;
}

/* A C string with a copy of the text, made with malloc: C frees it (the library's `whope_free`). */
static char *wh_new_cstring(wh_str s) {
    char *p = malloc((size_t)s.len + 1);
    if (!p) wh_panic("out of memory");
    if (s.len) memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = '\0';
    return p;
}

/* The text a C string holds, copied into a string. */
static wh_str wh_from_c(const char *text) {
    if (!text) wh_panic("c_string: the pointer is null");
    return wh_copy(text, strlen(text));
}

/* Text built piece by piece: `print`, interpolation, `string(x)`. */
typedef struct {
    char *data;
    int64_t len;
    int64_t cap;
} wh_buf;

static void wh_buf_add(wh_buf *b, const char *p, size_t n) {
    if (b->len + (int64_t)n > b->cap) {
        int64_t cap = b->cap ? b->cap * 2 : 32;
        while (cap < b->len + (int64_t)n) cap *= 2;
        char *data = wh_block((size_t)cap);
        if (b->len) memcpy(data, b->data, (size_t)b->len);
        wh_block_free(b->data);
        b->data = data;
        b->cap = cap;
    }
    if (n) memcpy(b->data + b->len, p, n);
    b->len += (int64_t)n;
}

static void wh_put_str(wh_buf *b, wh_str s) { wh_buf_add(b, s.ptr, (size_t)s.len); }
static void wh_put_lit(wh_buf *b, const char *text) { wh_buf_add(b, text, strlen(text)); }

/* The text built so far, as a string that owns the buffer. */
static wh_str wh_buf_done(wh_buf *b) {
    if (b->len == 0) {
        wh_block_free(b->data);
        return WH_STR("");
    }
    return (wh_str){b->data, b->len, &wh_hdr_of(b->data)->rc};
}

/* ---- Lists ----------------------------------------------------------------
 * One C type for every `[]T`: the length, the room, and the elements. The
 * element size is passed where it matters. A list has value semantics: the
 * compiler copies it (wh_clone_*) whenever a variable is read as a value, so
 * two variables never share elements. The elements live in a counted buffer
 * (see Memory) that owns what they hold. */

typedef struct {
    int64_t len;
    int64_t cap;
    void *data;
} wh_list;

static int64_t wh_index(int64_t i, int64_t len) {
    if (i < 0) i += len;
    if (i < 0 || i >= len) wh_panic("list index out of range");
    return i;
}

static void *wh_at(wh_list l, int64_t i, size_t size) {
    return (char *)l.data + (size_t)wh_index(i, l.len) * size;
}

static wh_list wh_list_new(int64_t n, size_t size) {
    if (n == 0) return (wh_list){0, 0, NULL};
    return (wh_list){n, n, wh_block((size_t)n * size)};
}

static wh_list wh_list_copy(wh_list l, size_t size) {
    wh_list r = wh_list_new(l.len, size);
    if (l.len) memcpy(r.data, l.data, (size_t)l.len * size);
    return r;
}

static void wh_list_reserve(wh_list *l, size_t size) {
    if (l->len < l->cap) return;
    if (l->cap > INT64_MAX / 2 / (int64_t)size) wh_panic("list too large");
    wh_unique(l->data);
    int64_t cap = l->cap ? l->cap * 2 : 4;
    void *data = wh_block((size_t)cap * size);
    if (l->len) memcpy(data, l->data, (size_t)l->len * size);
    wh_block_free(l->data);
    l->data = data;
    l->cap = cap;
}

static wh_list wh_slice(wh_list l, bool has_start, int64_t start, bool has_end, int64_t end,
                        size_t size) {
    if (!has_start) start = 0;
    else if (start < 0) start += l.len;
    if (!has_end) end = l.len;
    else if (end < 0) end += l.len;
    if (start < 0 || end > l.len || start > end) wh_panic("slice out of range");
    wh_list r = wh_list_new(end - start, size);
    if (end > start) memcpy(r.data, (char *)l.data + (size_t)start * size, (size_t)(end - start) * size);
    return r;
}

/* String methods. Strings are UTF-8 bytes; offsets and lengths count bytes. */

static int64_t wh_str_find(wh_str s, wh_str needle, int64_t from) {
    if (needle.len == 0) return from <= s.len ? from : -1;
    for (int64_t i = from; i + needle.len <= s.len; i++) {
        if (memcmp(s.ptr + i, needle.ptr, (size_t)needle.len) == 0) return i;
    }
    return -1;
}

static bool wh_str_contains(wh_str s, wh_str needle) {
    return wh_str_find(s, needle, 0) >= 0;
}

static bool wh_str_starts_with(wh_str s, wh_str p) {
    return p.len <= s.len && memcmp(s.ptr, p.ptr, (size_t)p.len) == 0;
}

static bool wh_str_ends_with(wh_str s, wh_str p) {
    return p.len <= s.len && memcmp(s.ptr + s.len - p.len, p.ptr, (size_t)p.len) == 0;
}

static int64_t wh_str_index_of(wh_str s, wh_str needle) {
    return wh_str_find(s, needle, 0);
}

static wh_str wh_str_trim(wh_str s) {
    int64_t a = 0, b = s.len;
    while (a < b && (s.ptr[a] == ' ' || (s.ptr[a] >= '\t' && s.ptr[a] <= '\r'))) a++;
    while (b > a && (s.ptr[b - 1] == ' ' || (s.ptr[b - 1] >= '\t' && s.ptr[b - 1] <= '\r'))) b--;
    return wh_str_view(s, a, b - a);
}

/* Only ASCII letters change case. */
static wh_str wh_str_upper(wh_str s) {
    wh_str r = wh_str_new((size_t)s.len);
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        ((char *)r.ptr)[i] = (c >= 'a' && c <= 'z') ? (char)(c - 32) : c;
    }
    return r;
}

static wh_str wh_str_lower(wh_str s) {
    wh_str r = wh_str_new((size_t)s.len);
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        ((char *)r.ptr)[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
    }
    return r;
}

static wh_str wh_str_replace(wh_str s, wh_str from, wh_str to) {
    int64_t count = 0;
    if (from.len > 0) {
        for (int64_t i = wh_str_find(s, from, 0); i >= 0; i = wh_str_find(s, from, i + from.len)) count++;
    }
    if (count == 0) {
        wh_str_retain(s);
        return s;
    }
    wh_str r = wh_str_new((size_t)(s.len + count * (to.len - from.len)));
    char *out = (char *)r.ptr;
    int64_t pos = 0;
    for (int64_t i = wh_str_find(s, from, 0); i >= 0; i = wh_str_find(s, from, pos)) {
        memcpy(out, s.ptr + pos, (size_t)(i - pos));
        out += i - pos;
        memcpy(out, to.ptr, (size_t)to.len);
        out += to.len;
        pos = i + from.len;
    }
    memcpy(out, s.ptr + pos, (size_t)(s.len - pos));
    return r;
}

static wh_str wh_str_repeat(wh_str s, int64_t n) {
    if (n < 0) wh_panic("repeat: negative count");
    if (s.len != 0 && n > INT64_MAX / 2 / s.len) wh_panic("repeat: string too large");
    wh_str r = wh_str_new((size_t)(s.len * n));
    for (int64_t i = 0; i < n; i++) memcpy((char *)r.ptr + i * s.len, s.ptr, (size_t)s.len);
    return r;
}

/* Reverses by character, so UTF-8 sequences stay whole. */
static wh_str wh_str_reverse(wh_str s) {
    wh_str r = wh_str_new((size_t)s.len);
    int64_t out = s.len;
    for (int64_t i = 0; i < s.len;) {
        int64_t n = 1;
        while (i + n < s.len && ((unsigned char)s.ptr[i + n] & 0xC0) == 0x80) n++;
        out -= n;
        memcpy((char *)r.ptr + out, s.ptr + i, (size_t)n);
        i += n;
    }
    return r;
}

static void wh_str_push(wh_list *l, wh_str part) {
    wh_list_reserve(l, sizeof(wh_str));
    ((wh_str *)l->data)[l->len++] = part;
}

/* An empty separator splits into characters (one UTF-8 sequence each). */
static wh_list wh_str_split(wh_str s, wh_str sep) {
    wh_list l = {0, 0, NULL};
    if (sep.len == 0) {
        for (int64_t i = 0; i < s.len;) {
            int64_t n = 1;
            while (i + n < s.len && ((unsigned char)s.ptr[i + n] & 0xC0) == 0x80) n++;
            wh_str_push(&l, wh_str_view(s, i, n));
            i += n;
        }
        return l;
    }
    int64_t pos = 0;
    for (int64_t i = wh_str_find(s, sep, 0); i >= 0; i = wh_str_find(s, sep, pos)) {
        wh_str_push(&l, wh_str_view(s, pos, i - pos));
        pos = i + sep.len;
    }
    wh_str_push(&l, wh_str_view(s, pos, s.len - pos));
    return l;
}

static wh_str wh_str_join(wh_list l, wh_str sep) {
    wh_str *parts = l.data;
    int64_t total = l.len > 1 ? sep.len * (l.len - 1) : 0;
    for (int64_t i = 0; i < l.len; i++) total += parts[i].len;
    wh_str r = wh_str_new((size_t)total);
    char *out = (char *)r.ptr;
    for (int64_t i = 0; i < l.len; i++) {
        if (i > 0) { memcpy(out, sep.ptr, (size_t)sep.len); out += sep.len; }
        memcpy(out, parts[i].ptr, (size_t)parts[i].len);
        out += parts[i].len;
    }
    return r;
}

/* ---- std.math ----------------------------------------------------------- */

#include <math.h>

static double wh_math_sqrt(double x) { return sqrt(x); }
static double wh_math_sin(double x) { return sin(x); }
static double wh_math_cos(double x) { return cos(x); }
static double wh_math_tan(double x) { return tan(x); }
static double wh_math_asin(double x) { return asin(x); }
static double wh_math_acos(double x) { return acos(x); }
static double wh_math_atan(double x) { return atan(x); }
static double wh_math_exp(double x) { return exp(x); }
static double wh_math_ln(double x) { return log(x); }
static double wh_math_log10(double x) { return log10(x); }
static double wh_math_log2(double x) { return log2(x); }
static double wh_math_floor(double x) { return floor(x); }
static double wh_math_ceil(double x) { return ceil(x); }
static double wh_math_round(double x) { return round(x); }
static double wh_math_trunc(double x) { return trunc(x); }
static double wh_math_atan2(double y, double x) { return atan2(y, x); }
static double wh_math_pow(double x, double y) { return pow(x, y); }
static double wh_math_hypot(double x, double y) { return hypot(x, y); }
static double wh_math_abs(double x) { return fabs(x); }
static double wh_math_min(double a, double b) { return (a != a || b != b) ? NAN : (a < b ? a : b); }
static double wh_math_max(double a, double b) { return (a != a || b != b) ? NAN : (a > b ? a : b); }
static double wh_math_clamp(double x, double lo, double hi) {
    if (lo > hi) wh_panic("clamp: the lower bound is above the upper bound");
    return wh_math_min(wh_math_max(x, lo), hi);
}
static int64_t wh_math_abs_int(int64_t x) {
    if (x == INT64_MIN) wh_panic("integer overflow in abs");
    return x < 0 ? -x : x;
}
static int64_t wh_math_min_int(int64_t a, int64_t b) { return a < b ? a : b; }
static int64_t wh_math_max_int(int64_t a, int64_t b) { return a > b ? a : b; }
static int64_t wh_math_clamp_int(int64_t x, int64_t lo, int64_t hi) {
    if (lo > hi) wh_panic("clamp: the lower bound is above the upper bound");
    return x < lo ? lo : (x > hi ? hi : x);
}

/* ---- Objects (classes) ------------------------------------------------------
 * Every class object starts with this header. `strong` counts the references
 * that keep it alive; when it reaches zero `destroy` runs `deinit` and releases
 * the fields. `weak` counts weak references: the memory stays until the last
 * one is gone, so a weak reference can tell that the object died. */

typedef struct {
    int64_t strong;
    int64_t weak;
    void (*destroy)(void *);
    int64_t cls; /* which class: picks the method for a call through an interface */
} wh_obj;

static void wh_retain(void *p) {
    if (p) ((wh_obj *)p)->strong++;
}

static void wh_release(void *p) {
    if (!p) return;
    wh_obj *o = p;
    if (--o->strong > 0) return;
    o->strong = INT64_MAX / 2; /* `deinit` may retain and release `self` */
    o->destroy(p);
    o->strong = 0;
    if (o->weak == 0) free(p);
}

static void wh_weak_retain(void *p) {
    if (p) ((wh_obj *)p)->weak++;
}

static void wh_weak_release(void *p) {
    if (!p) return;
    wh_obj *o = p;
    if (--o->weak == 0 && o->strong == 0) free(p);
}

/* ---- Functions as values ----------------------------------------------------
 * A lambda, or a function used as a value, is a function pointer and the environment it was closed over: a counted
 * object (a `wh_obj` followed by the captured values) or NULL when it captured nothing. The pointer is kept as a
 * generic function pointer and cast back to its real type to call it. The function takes the environment first. */

typedef struct {
    void (*call)(void);
    void *env;
} wh_closure;

/* ---- int: overflow and division by zero stop the program --------------- */

static int64_t wh_add(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_add_overflow(a, b, &r)) wh_panic("integer overflow in `+`");
    return r;
}

static int64_t wh_sub(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_sub_overflow(a, b, &r)) wh_panic("integer overflow in `-`");
    return r;
}

static int64_t wh_mul(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_mul_overflow(a, b, &r)) wh_panic("integer overflow in `*`");
    return r;
}

static int64_t wh_div(int64_t a, int64_t b) {
    if (b == 0) wh_panic("division by zero");
    if (a == INT64_MIN && b == -1) wh_panic("integer overflow in `/`");
    return a / b;
}

static int64_t wh_rem(int64_t a, int64_t b) {
    if (b == 0) wh_panic("division by zero in `%`");
    if (b == -1) return 0;
    return a % b;
}

static int64_t wh_neg(int64_t a) {
    if (a == INT64_MIN) wh_panic("integer overflow in `-`");
    return -a;
}

static int64_t wh_pow(int64_t base, int64_t exp) {
    if (exp < 0) wh_panic("negative exponent in `**` on int");
    int64_t result = 1;
    while (exp > 0) {
        if (exp & 1) result = wh_mul(result, base);
        exp >>= 1;
        if (exp > 0) {
            if (__builtin_mul_overflow(base, base, &base)) wh_panic("integer overflow in `**`");
        }
    }
    return result;
}

static int64_t wh_shl(int64_t a, int64_t b) {
    if (b < 0 || b > 63) wh_panic("shift amount must be between 0 and 63");
    return (int64_t)((uint64_t)a << b);
}

static int64_t wh_shr(int64_t a, int64_t b) {
    if (b < 0 || b > 63) wh_panic("shift amount must be between 0 and 63");
    return a >> b;
}

static int64_t wh_float_to_int(double value) {
    if (isnan(value)) wh_panic("cannot convert NaN to int");
    double truncated = trunc(value);
    if (truncated < -9223372036854775808.0 || truncated >= 9223372036854775808.0) {
        wh_panic("float too large to convert to int");
    }
    return (int64_t)truncated;
}

/* ---- Strings ------------------------------------------------------------ */

static wh_str wh_concat(wh_str a, wh_str b) {
    wh_str r = wh_str_new((size_t)(a.len + b.len));
    if (a.len) memcpy((char *)r.ptr, a.ptr, (size_t)a.len);
    if (b.len) memcpy((char *)r.ptr + a.len, b.ptr, (size_t)b.len);
    return r;
}

static int wh_str_cmp(wh_str a, wh_str b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int c = n ? memcmp(a.ptr, b.ptr, (size_t)n) : 0;
    if (c != 0) return c;
    return (a.len > b.len) - (a.len < b.len);
}

static bool wh_str_eq(wh_str a, wh_str b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.ptr, b.ptr, (size_t)a.len) == 0);
}

/* ---- Maps and sets --------------------------------------------------------
 * One C type for every `map[K, V]` and `set[T]`: the entries live in two
 * arrays in the order they were added (keys, values), and an open-addressing
 * table of entry numbers finds them by key. A set has no values. Keys are
 * `int`, `bool` or `string`. Like lists, maps are copied by the compiler
 * (wh_clone_*) when a variable is read as a value. */

typedef struct {
    int64_t len;
    int64_t cap;
    void *keys;
    void *vals;
    int64_t *index; /* entry number + 1, or 0 for an empty slot */
    int64_t icap;   /* a power of two, or 0 */
} wh_map;

enum { WH_K_INT, WH_K_BOOL, WH_K_STR };

static uint64_t wh_hash(int kind, const void *key) {
    if (kind == WH_K_INT) {
        uint64_t x = *(const uint64_t *)key;
        x ^= x >> 33;
        x *= 0xff51afd7ed558ccdULL;
        x ^= x >> 33;
        return x;
    }
    if (kind == WH_K_BOOL) return *(const bool *)key;
    wh_str s = *(const wh_str *)key;
    uint64_t h = 1469598103934665603ULL;
    for (int64_t i = 0; i < s.len; i++) {
        h ^= (unsigned char)s.ptr[i];
        h *= 1099511628211ULL;
    }
    return h;
}

static bool wh_key_eq(int kind, const void *a, const void *b) {
    if (kind == WH_K_INT) return *(const int64_t *)a == *(const int64_t *)b;
    if (kind == WH_K_BOOL) return *(const bool *)a == *(const bool *)b;
    return wh_str_eq(*(const wh_str *)a, *(const wh_str *)b);
}

static int64_t wh_map_find(wh_map m, int kind, size_t ks, const void *key) {
    if (!m.icap) return -1;
    uint64_t mask = (uint64_t)m.icap - 1;
    uint64_t i = wh_hash(kind, key) & mask;
    for (;;) {
        int64_t e = m.index[i];
        if (e == 0) return -1;
        if (wh_key_eq(kind, (char *)m.keys + (size_t)(e - 1) * ks, key)) return e - 1;
        i = (i + 1) & mask;
    }
}

/* Rebuilds the table for the first `m->len` entries, with room for `want` entries. */
static void wh_map_reindex(wh_map *m, int kind, size_t ks, int64_t want) {
    int64_t icap = 8;
    while (icap < want * 2) icap *= 2;
    free(m->index);
    m->index = wh_alloc((size_t)icap * sizeof(int64_t));
    memset(m->index, 0, (size_t)icap * sizeof(int64_t));
    m->icap = icap;
    uint64_t mask = (uint64_t)icap - 1;
    for (int64_t e = 0; e < m->len; e++) {
        uint64_t i = wh_hash(kind, (char *)m->keys + (size_t)e * ks) & mask;
        while (m->index[i]) i = (i + 1) & mask;
        m->index[i] = e + 1;
    }
}

/* The value slot of `key`, adding the key when it is new. */
static void *wh_map_slot(wh_map *m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = wh_map_find(*m, kind, ks, key);
    if (e < 0) {
        wh_unique(m->keys);
        if (m->len == m->cap) {
            int64_t cap = m->cap ? m->cap * 2 : 4;
            void *keys = wh_block((size_t)cap * ks);
            if (m->len) memcpy(keys, m->keys, (size_t)m->len * ks);
            wh_block_free(m->keys);
            m->keys = keys;
            if (vs) {
                void *vals = wh_alloc((size_t)cap * vs);
                if (m->len) memcpy(vals, m->vals, (size_t)m->len * vs);
                free(m->vals);
                m->vals = vals;
            }
            m->cap = cap;
        }
        /* The map keeps its own count of a string key. */
        if (kind == WH_K_STR) wh_str_retain(*(const wh_str *)key);
        if ((m->len + 1) * 2 > m->icap) wh_map_reindex(m, kind, ks, m->len + 1);
        e = m->len++;
        memcpy((char *)m->keys + (size_t)e * ks, key, ks);
        /* A new value starts as zeros: no object, so assigning to it releases nothing. */
        if (vs) memset((char *)m->vals + (size_t)e * vs, 0, vs);
        uint64_t mask = (uint64_t)m->icap - 1;
        uint64_t i = wh_hash(kind, key) & mask;
        while (m->index[i]) i = (i + 1) & mask;
        m->index[i] = e + 1;
    }
    return vs ? (char *)m->vals + (size_t)e * vs : NULL;
}

static void *wh_map_at(wh_map m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = wh_map_find(m, kind, ks, key);
    if (e < 0) wh_panic("key not found in map");
    return (char *)m.vals + (size_t)e * vs;
}

static bool wh_map_remove(wh_map *m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = wh_map_find(*m, kind, ks, key);
    if (e < 0) return false;
    wh_unique(m->keys);
    if (kind == WH_K_STR) wh_str_release(((wh_str *)m->keys)[e]);
    int64_t after = m->len - e - 1;
    if (after) {
        memmove((char *)m->keys + (size_t)e * ks, (char *)m->keys + (size_t)(e + 1) * ks, (size_t)after * ks);
        if (vs) memmove((char *)m->vals + (size_t)e * vs, (char *)m->vals + (size_t)(e + 1) * vs, (size_t)after * vs);
    }
    m->len--;
    wh_map_reindex(m, kind, ks, m->len);
    return true;
}

/* A copy with buffers of its own; the compiler takes care of the values. */
static wh_map wh_map_copy(wh_map m, int kind, size_t ks, size_t vs) {
    if (m.len == 0) return (wh_map){0};
    wh_map r = {m.len, m.len, wh_block((size_t)m.len * ks), NULL, NULL, 0};
    memcpy(r.keys, m.keys, (size_t)m.len * ks);
    if (kind == WH_K_STR) {
        for (int64_t i = 0; i < m.len; i++) wh_str_retain(((wh_str *)m.keys)[i]);
    }
    if (vs) {
        r.vals = wh_alloc((size_t)m.len * vs);
        if (m.len) memcpy(r.vals, m.vals, (size_t)m.len * vs);
    }
    wh_map_reindex(&r, kind, ks, m.len);
    return r;
}

/* Frees the buffers of a map whose last count is gone; its values were released already. */
static void wh_map_free(wh_map m, int kind) {
    if (kind == WH_K_STR) {
        for (int64_t i = 0; i < m.len; i++) wh_str_release(((wh_str *)m.keys)[i]);
    }
    wh_block_free(m.keys);
    free(m.vals);
    free(m.index);
}

static void wh_put_int(wh_buf *b, int64_t value) {
    char buffer[32];
    int len = snprintf(buffer, sizeof buffer, "%" PRId64, value);
    wh_buf_add(b, buffer, (size_t)len);
}

static wh_str wh_int_str(int64_t value) {
    wh_buf b = {0};
    wh_put_int(&b, value);
    return wh_buf_done(&b);
}

/* The shortest text that reads back as the same float, written like Python
 * does: fixed notation for exponents from -4 to 15 (0.1, 100.0), scientific
 * otherwise (1e+21, 1.5e-07). There is always a `.` or an exponent, so a
 * float never looks like an int. */
static void wh_put_float(wh_buf *b, double value) {
    if (isnan(value) || isinf(value)) {
        wh_put_lit(b, isnan(value) ? "nan" : value > 0 ? "inf" : "-inf");
        return;
    }
    char buffer[64];
    int digits = 1;
    for (; digits < 17; digits++) {
        snprintf(buffer, sizeof buffer, "%.*e", digits - 1, value);
        if (strtod(buffer, NULL) == value) break;
    }
    int exponent = atoi(strchr(buffer, 'e') + 1);
    int len;
    if (exponent < -4 || exponent >= 16) {
        len = snprintf(buffer, sizeof buffer, "%.*e", digits - 1, value);
    } else {
        int decimals = digits - 1 - exponent;
        len = snprintf(buffer, sizeof buffer, "%.*f", decimals > 0 ? decimals : 0, value);
        if (!strchr(buffer, '.')) {
            buffer[len++] = '.';
            buffer[len++] = '0';
        }
    }
    wh_buf_add(b, buffer, (size_t)len);
}

static wh_str wh_float_str(double value) {
    wh_buf b = {0};
    wh_put_float(&b, value);
    return wh_buf_done(&b);
}

static void wh_put_bool(wh_buf *b, bool value) { wh_put_lit(b, value ? "true" : "false"); }

static wh_str wh_bool_str(bool value) {
    return value ? WH_STR("true") : WH_STR("false");
}

/* ---- Input and output ----------------------------------------------------- */

static void wh_write(wh_str text) {
    fwrite(text.ptr, 1, (size_t)text.len, stdout);
}

/* Writes what was built, then frees it. */
static void wh_buf_print(wh_buf *b) {
    fwrite(b->data, 1, (size_t)b->len, stdout);
    wh_block_free(b->data);
}

/* One line from a stream, without its line break; `*any` tells whether anything was read. */
static wh_str wh_read_line(FILE *f, bool *any) {
    wh_buf b = {0};
    int c;
    *any = false;
    while ((c = getc(f)) != EOF) {
        *any = true;
        if (c == '\n') break;
        char ch = (char)c;
        wh_buf_add(&b, &ch, 1);
    }
    if (b.len > 0 && b.data[b.len - 1] == '\r') b.len--;
    return wh_buf_done(&b);
}

/* One line from standard input, without its line break; "" at end of input. */
static wh_str wh_input(wh_str prompt) {
    wh_write(prompt);
    fflush(stdout);
    bool any;
    return wh_read_line(stdin, &any);
}

/* ---- std.io and std.fs -----------------------------------------------------
 * Functions that can fail give `{ ok, value, error }`; the compiler turns that
 * into the program's own `!T` or `?T`. Paths are copied to C strings. */

#include <errno.h>
#include <sys/stat.h>
#ifdef _WIN32
/* The C runtime's wide functions take UTF-16 paths; windows.h is left out so
 * its macros (`near`, `far`, `min`...) cannot clash with names in programs. */
#include <direct.h>
#include <fcntl.h>
#include <io.h>
#include <wchar.h>
#else
#include <dirent.h>
#endif

typedef struct { bool ok; wh_str value; wh_str error; } wh_try_str;
typedef struct { bool ok; wh_str error; } wh_try_void;
typedef struct { bool ok; wh_list value; wh_str error; } wh_try_list;

/* A C string the caller frees. */
static char *wh_cstr(wh_str s) {
    char *p = wh_alloc((size_t)s.len + 1);
    memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = '\0';
    return p;
}

#ifdef _WIN32
/* UTF-8 to UTF-16, for the wide functions of the C runtime; the caller frees it. */
static wchar_t *wh_wide(wh_str s) {
    wchar_t *w = wh_alloc(((size_t)s.len + 1) * sizeof(wchar_t));
    size_t n = 0;
    for (int64_t i = 0; i < s.len;) {
        unsigned char c = (unsigned char)s.ptr[i];
        uint32_t cp;
        int len = c < 0x80 ? 1 : c >> 5 == 6 ? 2 : c >> 4 == 14 ? 3 : 4;
        if (i + len > s.len) len = 1;
        cp = len == 1 ? c : len == 2 ? c & 0x1F : len == 3 ? c & 0x0F : c & 0x07;
        for (int k = 1; k < len; k++) cp = (cp << 6) | ((unsigned char)s.ptr[i + k] & 0x3F);
        i += len;
        if (cp >= 0x10000) {
            cp -= 0x10000;
            w[n++] = (wchar_t)(0xD800 + (cp >> 10));
            w[n++] = (wchar_t)(0xDC00 + (cp & 0x3FF));
        } else {
            w[n++] = (wchar_t)cp;
        }
    }
    w[n] = 0;
    return w;
}

/* UTF-16 to UTF-8, for names the system gives back. */
static wh_str wh_narrow(const wchar_t *w) {
    size_t len = wcslen(w);
    char *p = wh_alloc(len * 3 + 1); /* freed below, once the length is known */
    size_t n = 0;
    for (size_t i = 0; i < len; i++) {
        uint32_t cp = (uint16_t)w[i];
        if (cp >= 0xD800 && cp < 0xDC00 && i + 1 < len) {
            cp = 0x10000 + ((cp - 0xD800) << 10) + ((uint16_t)w[++i] - 0xDC00);
        }
        if (cp < 0x80) {
            p[n++] = (char)cp;
        } else if (cp < 0x800) {
            p[n++] = (char)(0xC0 | cp >> 6);
            p[n++] = (char)(0x80 | (cp & 0x3F));
        } else if (cp < 0x10000) {
            p[n++] = (char)(0xE0 | cp >> 12);
            p[n++] = (char)(0x80 | (cp >> 6 & 0x3F));
            p[n++] = (char)(0x80 | (cp & 0x3F));
        } else {
            p[n++] = (char)(0xF0 | cp >> 18);
            p[n++] = (char)(0x80 | (cp >> 12 & 0x3F));
            p[n++] = (char)(0x80 | (cp >> 6 & 0x3F));
            p[n++] = (char)(0x80 | (cp & 0x3F));
        }
    }
    wh_str r = wh_copy(p, n);
    free(p);
    return r;
}

static FILE *wh_open(wh_str path, const char *mode) {
    wchar_t wmode[4] = {0};
    for (int i = 0; i < 3 && mode[i]; i++) wmode[i] = (wchar_t)mode[i];
    wchar_t *w = wh_wide(path);
    FILE *f = _wfopen(w, wmode);
    free(w);
    return f;
}

static bool wh_sys_exists(wh_str path) {
    struct _stat64 st;
    wchar_t *w = wh_wide(path);
    bool found = _wstat64(w, &st) == 0;
    free(w);
    return found;
}

/* Like POSIX remove(): a file, or an empty directory. */
static int wh_sys_remove(wh_str path) {
    wchar_t *w = wh_wide(path);
    struct _stat64 st;
    int r = _wstat64(w, &st) == 0 && (st.st_mode & _S_IFDIR) ? _wrmdir(w) : _wremove(w);
    free(w);
    return r;
}

static int wh_sys_mkdir(wh_str path) {
    wchar_t *w = wh_wide(path);
    int r = _wmkdir(w);
    free(w);
    return r;
}
#else
static FILE *wh_open(wh_str path, const char *mode) {
    char *c = wh_cstr(path);
    FILE *f = fopen(c, mode);
    free(c);
    return f;
}

static bool wh_sys_exists(wh_str path) {
    struct stat st;
    char *c = wh_cstr(path);
    bool found = stat(c, &st) == 0;
    free(c);
    return found;
}

static int wh_sys_remove(wh_str path) {
    char *c = wh_cstr(path);
    int r = remove(c);
    free(c);
    return r;
}

static int wh_sys_mkdir(wh_str path) {
    char *c = wh_cstr(path);
    int r = mkdir(c, 0777);
    free(c);
    return r;
}
#endif

/* "cannot <what> <path>: <reason>" */
static wh_str wh_os_error(const char *what, wh_str path) {
    const char *reason = strerror(errno);
    wh_buf b = {0};
    wh_put_lit(&b, "cannot ");
    wh_put_lit(&b, what);
    wh_put_lit(&b, " ");
    wh_put_str(&b, path);
    wh_put_lit(&b, ": ");
    wh_put_lit(&b, reason);
    return wh_buf_done(&b);
}

/* ---- Secrets ---------------------------------------------------------------
 * A secret is a counted string whose buffer is overwritten when the last count goes. Best effort: what was copied
 * out of it by other means (bytes written elsewhere) is not wiped. */

static wh_str wh_secrets_wrap(wh_str s) {
    if (s.len == 0) return WH_STR("");
    wh_str r = wh_str_new((size_t)s.len);
    memcpy((char *)r.ptr, s.ptr, (size_t)s.len);
    wh_hdr_of((void *)r.ptr)->wipe = s.len;
    return r;
}

static wh_try_str wh_secrets_get(wh_str name) {
    char *c = wh_cstr(name);
    const char *v = getenv(c);
    free(c);
    if (!v) {
        wh_buf b = {0};
        wh_put_lit(&b, "the secret `");
        wh_put_str(&b, name);
        wh_put_lit(&b, "` is not set in the environment");
        return (wh_try_str){false, {"", 0, NULL}, wh_buf_done(&b)};
    }
    wh_str text = {v, (int64_t)strlen(v), NULL};
    return (wh_try_str){true, wh_secrets_wrap(text), {"", 0, NULL}};
}

/* Takes the same time whatever the bytes are, when the lengths match. */
static bool wh_secrets_equal(wh_str a, wh_str b) {
    if (a.len != b.len) return false;
    unsigned char diff = 0;
    for (int64_t i = 0; i < a.len; i++) diff |= (unsigned char)a.ptr[i] ^ (unsigned char)b.ptr[i];
    return diff == 0;
}

static void wh_io_stdout_write(wh_str s) { fwrite(s.ptr, 1, (size_t)s.len, stdout); }
static void wh_io_stdout_flush(void) { fflush(stdout); }
static void wh_io_stderr_write(wh_str s) {
    fflush(stdout);
    fwrite(s.ptr, 1, (size_t)s.len, stderr);
}

/* A line without its line break; not ok at the end of input. */
static wh_try_str wh_io_stdin_read_line(void) {
    fflush(stdout);
    bool any;
    wh_str line = wh_read_line(stdin, &any);
    if (!any) return (wh_try_str){false, {"", 0, NULL}, {"", 0, NULL}};
    return (wh_try_str){true, line, {"", 0, NULL}};
}

static wh_str wh_read_stream(FILE *f) {
    wh_buf b = {0};
    char chunk[4096];
    size_t n;
    while ((n = fread(chunk, 1, sizeof chunk, f)) > 0) wh_buf_add(&b, chunk, n);
    return wh_buf_done(&b);
}

static wh_str wh_io_stdin_read_all(void) {
    fflush(stdout);
    return wh_read_stream(stdin);
}

static wh_try_str wh_fs_read(wh_str path) {
    FILE *f = wh_open(path, "rb");
    if (!f) return (wh_try_str){false, {"", 0, NULL}, wh_os_error("read", path)};
    wh_str text = wh_read_stream(f);
    bool failed = ferror(f);
    fclose(f);
    if (failed) {
        wh_str_release(text);
        return (wh_try_str){false, {"", 0, NULL}, wh_os_error("read", path)};
    }
    return (wh_try_str){true, text, {"", 0, NULL}};
}

static wh_try_void wh_fs_put(wh_str path, wh_str text, const char *mode, const char *what) {
    FILE *f = wh_open(path, mode);
    if (!f) return (wh_try_void){false, wh_os_error(what, path)};
    size_t n = fwrite(text.ptr, 1, (size_t)text.len, f);
    if (fclose(f) != 0 || n != (size_t)text.len) return (wh_try_void){false, wh_os_error(what, path)};
    return (wh_try_void){true, {"", 0, NULL}};
}

static wh_try_void wh_fs_write(wh_str path, wh_str text) { return wh_fs_put(path, text, "wb", "write"); }
static wh_try_void wh_fs_append(wh_str path, wh_str text) { return wh_fs_put(path, text, "ab", "append to"); }

static bool wh_fs_exists(wh_str path) {
    return wh_sys_exists(path);
}

static wh_try_void wh_fs_remove(wh_str path) {
    if (wh_sys_remove(path) != 0) return (wh_try_void){false, wh_os_error("remove", path)};
    return (wh_try_void){true, {"", 0, NULL}};
}

static wh_try_void wh_fs_mkdir(wh_str path) {
    if (wh_sys_mkdir(path) != 0) return (wh_try_void){false, wh_os_error("create the directory", path)};
    return (wh_try_void){true, {"", 0, NULL}};
}

static int wh_str_sort(const void *a, const void *b) {
    return wh_str_cmp(*(const wh_str *)a, *(const wh_str *)b);
}

/* The names in a directory, sorted, without `.` and `..`. */
static wh_try_list wh_fs_list(wh_str path) {
#ifdef _WIN32
    wh_str pattern = wh_concat(path, WH_STR("\\*"));
    wchar_t *wide = wh_wide(pattern);
    wh_str_release(pattern);
    struct _wfinddata64_t found;
    intptr_t h = _wfindfirst64(wide, &found);
    free(wide);
    if (h == -1) return (wh_try_list){false, {0, 0, NULL}, wh_os_error("list", path)};
    wh_list l = {0, 0, NULL};
    do {
        if (wcscmp(found.name, L".") == 0 || wcscmp(found.name, L"..") == 0) continue;
        wh_str_push(&l, wh_narrow(found.name));
    } while (_wfindnext64(h, &found) == 0);
    _findclose(h);
#else
    char *c = wh_cstr(path);
    DIR *d = opendir(c);
    free(c);
    if (!d) return (wh_try_list){false, {0, 0, NULL}, wh_os_error("list", path)};
    wh_list l = {0, 0, NULL};
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        wh_str_push(&l, wh_copy(e->d_name, strlen(e->d_name)));
    }
    closedir(d);
#endif
    if (l.len > 1) qsort(l.data, (size_t)l.len, sizeof(wh_str), wh_str_sort);
    return (wh_try_list){true, l, {"", 0, NULL}};
}

/* ---- Indexing strings and formats ------------------------------------------ */

static bool wh_str_boundary(wh_str s, int64_t i) {
    return i <= 0 || i >= s.len || ((unsigned char)s.ptr[i] & 0xC0) != 0x80;
}

/* The character that starts at byte `i`; a negative `i` counts from the end. */
static wh_str wh_str_at(wh_str s, int64_t i) {
    int64_t at = i < 0 ? i + s.len : i;
    if (at < 0 || at >= s.len) wh_panic("string index out of range");
    if (!wh_str_boundary(s, at)) wh_panic("string index in the middle of a character");
    int64_t n = 1;
    while (at + n < s.len && ((unsigned char)s.ptr[at + n] & 0xC0) == 0x80) n++;
    return wh_str_view(s, at, n);
}

static wh_str wh_str_slice(wh_str s, bool has_start, int64_t start, bool has_end, int64_t end) {
    if (!has_start) start = 0;
    else if (start < 0) start += s.len;
    if (!has_end) end = s.len;
    else if (end < 0) end += s.len;
    if (start < 0 || end > s.len || start > end) wh_panic("slice out of range");
    if (!wh_str_boundary(s, start) || !wh_str_boundary(s, end)) {
        wh_panic("slice in the middle of a character");
    }
    return wh_str_view(s, start, end - start);
}

static wh_str wh_fmt_fixed(double x, int64_t digits) {
    int n = snprintf(NULL, 0, "%.*f", (int)digits, x);
    char *p = wh_alloc((size_t)n + 1);
    snprintf(p, (size_t)n + 1, "%.*f", (int)digits, x);
    wh_str r = wh_copy(p, (size_t)n);
    free(p);
    return r;
}

static wh_str wh_fmt_radix(int64_t x, int64_t base, bool upper) {
    const char *digits = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    char buf[72];
    int pos = 72;
    uint64_t m = x < 0 ? (uint64_t)0 - (uint64_t)x : (uint64_t)x;
    do {
        buf[--pos] = digits[m % (uint64_t)base];
        m /= (uint64_t)base;
    } while (m);
    if (x < 0) buf[--pos] = '-';
    return wh_copy(buf + pos, (size_t)(72 - pos));
}

static int64_t wh_str_chars(wh_str s) {
    int64_t n = 0;
    for (int64_t i = 0; i < s.len; i++) n += ((unsigned char)s.ptr[i] & 0xC0) != 0x80;
    return n;
}

/* Pads to `width` characters with `fill`: align 0 left, 1 right, 2 centre. */
static wh_str wh_fmt_pad(wh_str s, int64_t width, int64_t align, wh_str fill) {
    int64_t missing = width - wh_str_chars(s);
    if (missing <= 0) {
        wh_str_retain(s);
        return s;
    }
    int64_t before = align == 1 ? missing : align == 2 ? missing / 2 : 0;
    int64_t after = missing - before;
    wh_str r = wh_str_new((size_t)(s.len + missing * fill.len));
    char *out = (char *)r.ptr;
    for (int64_t i = 0; i < before; i++, out += fill.len) memcpy(out, fill.ptr, (size_t)fill.len);
    memcpy(out, s.ptr, (size_t)s.len);
    out += s.len;
    for (int64_t i = 0; i < after; i++, out += fill.len) memcpy(out, fill.ptr, (size_t)fill.len);
    return r;
}

/* Zeros after the sign: -0042. */
static wh_str wh_fmt_zero(wh_str s, int64_t width) {
    int64_t missing = width - s.len;
    if (missing <= 0) {
        wh_str_retain(s);
        return s;
    }
    int64_t sign = s.len > 0 && s.ptr[0] == '-';
    wh_str r = wh_str_new((size_t)width);
    char *out = (char *)r.ptr;
    memcpy(out, s.ptr, (size_t)sign);
    memset(out + sign, '0', (size_t)missing);
    memcpy(out + sign + missing, s.ptr + sign, (size_t)(s.len - sign));
    return r;
}

/* ---- Durations and std.time -------------------------------------------------
 * A Duration is a number of nanoseconds in an int64_t. */

#include <time.h>

/* `whole` and, when not zero, `.fraction` with `digits` digits, trailing zeros dropped. */
static void wh_dur_part(char *buf, size_t size, uint64_t whole, uint64_t fraction, int digits,
                        const char *unit) {
    char frac[24] = "";
    if (fraction) {
        snprintf(frac, sizeof frac, ".%0*" PRIu64, digits, fraction);
        size_t n = strlen(frac);
        while (n > 1 && frac[n - 1] == '0') frac[--n] = '\0';
    }
    snprintf(buf, size, "%" PRIu64 "%s%s", whole, frac, unit);
}

/* 1h30min, 1.5s, 250ms, 0s */
static void wh_put_dur(wh_buf *b, int64_t d) {
    if (d == 0) {
        wh_put_lit(b, "0s");
        return;
    }
    char buf[96];
    char *out = buf;
    size_t left = sizeof buf;
    if (d < 0) {
        *out++ = '-';
        left--;
    }
    uint64_t u = d < 0 ? (uint64_t)0 - (uint64_t)d : (uint64_t)d;
    if (u < 1000) {
        wh_dur_part(out, left, u, 0, 0, "ns");
    } else if (u < 1000000) {
        wh_dur_part(out, left, u / 1000, u % 1000, 3, "us");
    } else if (u < 1000000000) {
        wh_dur_part(out, left, u / 1000000, u % 1000000, 6, "ms");
    } else {
        uint64_t s = u / 1000000000, ns = u % 1000000000;
        uint64_t h = s / 3600, m = s % 3600 / 60;
        s %= 60;
        int n = 0;
        if (h) n += snprintf(out + n, left - (size_t)n, "%" PRIu64 "h", h);
        if (m || (h && (s || ns))) n += snprintf(out + n, left - (size_t)n, "%" PRIu64 "min", m);
        if (s || ns) wh_dur_part(out + n, left - (size_t)n, s, ns, 9, "s");
    }
    wh_put_lit(b, buf);
}

static wh_str wh_dur_str(int64_t d) {
    wh_buf b = {0};
    wh_put_dur(&b, d);
    return wh_buf_done(&b);
}

static double wh_dur_seconds(int64_t d) { return (double)d / 1e9; }
static int64_t wh_dur_millis(int64_t d) { return d / 1000000; }
static int64_t wh_dur_nanos(int64_t d) { return d; }

#ifdef _WIN32
/* Declared here instead of including windows.h (see std.fs above). */
__declspec(dllimport) int __stdcall QueryPerformanceCounter(long long *count);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(long long *frequency);
__declspec(dllimport) void __stdcall Sleep(unsigned long milliseconds);
__declspec(dllimport) void __stdcall GetSystemTimeAsFileTime(unsigned long long *time);

static int64_t wh_time_clock(void) {
    long long count, freq;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&freq);
    return (int64_t)(count / freq * 1000000000 + count % freq * 1000000000 / freq);
}

/* Whole milliseconds, rounded up, so a sleep is never shorter than asked. */
static void wh_time_sleep(int64_t d) {
    if (d <= 0) return;
    fflush(stdout);
    int64_t ms = d / 1000000 + (d % 1000000 != 0);
    while (ms > 0) {
        unsigned long step = ms > 86400000 ? 86400000 : (unsigned long)ms;
        Sleep(step);
        ms -= step;
    }
}

static int64_t wh_time_unix(void) { return (int64_t)time(NULL); }

static int64_t wh_time_unix_ms(void) {
    unsigned long long t; /* 100 ns ticks since 1601-01-01 */
    GetSystemTimeAsFileTime(&t);
    return (int64_t)((t - 116444736000000000ULL) / 10000);
}
#else
/* Monotonic: only differences between two readings mean something. */
static int64_t wh_time_clock(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static void wh_time_sleep(int64_t d) {
    if (d <= 0) return;
    fflush(stdout);
    struct timespec t = {(time_t)(d / 1000000000), (long)(d % 1000000000)};
    while (nanosleep(&t, &t) != 0 && errno == EINTR) {
    }
}

static int64_t wh_time_unix(void) { return (int64_t)time(NULL); }

static int64_t wh_time_unix_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
#endif

/* Called first by `main`. On Windows: no \r added to output, and UTF-8 in the console. */
#ifdef _WIN32
__declspec(dllimport) int __stdcall SetConsoleOutputCP(unsigned int code_page);
#endif
static void wh_init(void) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
    _setmode(_fileno(stderr), _O_BINARY);
    _setmode(_fileno(stdin), _O_BINARY);
    SetConsoleOutputCP(65001);
#endif
}
