/* harpia runtime, roadmap phase 2.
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
} hp_str;

#define HP_STR(text) ((hp_str){(text), sizeof(text) - 1, NULL})

/* ---- Errors ---------------------------------------------------------- */

static void hp_panic(const char *message) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", message);
    /* At once, without the exit handlers: nothing is released on the way out. */
    _Exit(101);
}

/* A pointer that is read or written must not be null. */
static void *hp_nn(void *p) {
    if (!p) hp_panic("a null pointer was read or written");
    return p;
}

/* A failed `assert` or `assert_eq`: the message says what and where. */
static void hp_assert_failed(hp_str message) {
    fflush(stdout);
    fprintf(stderr, "assertion failed: %.*s\n", (int)message.len, message.ptr);
    _Exit(101);
}

static void *hp_alloc(size_t size) {
    void *memory = malloc(size ? size : 1);
    if (!memory) hp_panic("out of memory");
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
} hp_hdr;

static void *hp_block(size_t size) {
    hp_hdr *h = hp_alloc(sizeof(hp_hdr) + size);
    h->rc = 1;
    h->wipe = 0;
    return h + 1;
}

/* Overwrites memory in a way the C compiler may not remove. */
static void hp_wipe(void *p, size_t n) {
    volatile unsigned char *v = p;
    while (n--) *v++ = 0;
}

static hp_hdr *hp_hdr_of(void *data) { return (hp_hdr *)data - 1; }

static void hp_block_free(void *data) {
    if (data) free(hp_hdr_of(data));
}

/* A buffer about to change must not be seen by any other value. */
static void hp_unique(void *data) {
    if (data && hp_hdr_of(data)->rc != 1) hp_panic("internal error: a shared buffer was changed");
}

static void hp_str_retain(hp_str s) {
    if (s.rc) ++*s.rc;
}

static void hp_str_release(hp_str s) {
    if (s.rc && --*s.rc == 0) {
        hp_hdr *h = (hp_hdr *)s.rc; /* the count is the first field of the header */
        if (h->wipe) hp_wipe(h + 1, (size_t)h->wipe);
        free(h);
    }
}

/* A new string of `len` bytes, to be filled in; its one count goes to the caller. */
static hp_str hp_str_new(size_t len) {
    if (len == 0) return HP_STR("");
    char *data = hp_block(len);
    return (hp_str){data, (int64_t)len, &hp_hdr_of(data)->rc};
}

/* `len` bytes of `s` from byte `at`, sharing its buffer. */
static hp_str hp_str_view(hp_str s, int64_t at, int64_t len) {
    if (len == 0) return HP_STR("");
    hp_str_retain(s);
    return (hp_str){s.ptr + at, len, s.rc};
}

static hp_str hp_copy(const char *text, size_t len) {
    hp_str r = hp_str_new(len);
    if (len) memcpy((char *)r.ptr, text, len);
    return r;
}

/* A string lent to C: a copy with a NUL after the text, owned by the caller (it is released like any string). */
static hp_str hp_lend_cstr(hp_str s) {
    hp_str r = hp_str_new((size_t)s.len + 1);
    if (s.len) memcpy((char *)r.ptr, s.ptr, (size_t)s.len);
    ((char *)r.ptr)[s.len] = '\0';
    r.len = s.len;
    return r;
}

/* A C string with a copy of the text, made with malloc: C frees it (the library's `harpia_free`). */
static char *hp_new_cstring(hp_str s) {
    char *p = malloc((size_t)s.len + 1);
    if (!p) hp_panic("out of memory");
    if (s.len) memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = '\0';
    return p;
}

/* The text a C string holds, copied into a string. */
static hp_str hp_from_c(const char *text) {
    if (!text) hp_panic("c_string: the pointer is null");
    return hp_copy(text, strlen(text));
}

/* Text built piece by piece: `print`, interpolation, `string(x)`. */
typedef struct {
    char *data;
    int64_t len;
    int64_t cap;
} hp_buf;

static void hp_buf_add(hp_buf *b, const char *p, size_t n) {
    if (b->len + (int64_t)n > b->cap) {
        int64_t cap = b->cap ? b->cap * 2 : 32;
        while (cap < b->len + (int64_t)n) cap *= 2;
        char *data = hp_block((size_t)cap);
        if (b->len) memcpy(data, b->data, (size_t)b->len);
        hp_block_free(b->data);
        b->data = data;
        b->cap = cap;
    }
    if (n) memcpy(b->data + b->len, p, n);
    b->len += (int64_t)n;
}

static void hp_put_str(hp_buf *b, hp_str s) { hp_buf_add(b, s.ptr, (size_t)s.len); }
static void hp_put_lit(hp_buf *b, const char *text) { hp_buf_add(b, text, strlen(text)); }

/* The text built so far, as a string that owns the buffer. */
static hp_str hp_buf_done(hp_buf *b) {
    if (b->len == 0) {
        hp_block_free(b->data);
        return HP_STR("");
    }
    return (hp_str){b->data, b->len, &hp_hdr_of(b->data)->rc};
}

/* ---- Lists ----------------------------------------------------------------
 * One C type for every `[]T`: the length, the room, and the elements. The
 * element size is passed where it matters. A list has value semantics: the
 * compiler copies it (hp_clone_*) whenever a variable is read as a value, so
 * two variables never share elements. The elements live in a counted buffer
 * (see Memory) that owns what they hold. */

typedef struct {
    int64_t len;
    int64_t cap;
    void *data;
} hp_list;

static int64_t hp_index(int64_t i, int64_t len) {
    if (i < 0) i += len;
    if (i < 0 || i >= len) hp_panic("list index out of range");
    return i;
}

static void *hp_at(hp_list l, int64_t i, size_t size) {
    return (char *)l.data + (size_t)hp_index(i, l.len) * size;
}

static hp_list hp_list_new(int64_t n, size_t size) {
    if (n == 0) return (hp_list){0, 0, NULL};
    return (hp_list){n, n, hp_block((size_t)n * size)};
}

static hp_list hp_list_copy(hp_list l, size_t size) {
    hp_list r = hp_list_new(l.len, size);
    if (l.len) memcpy(r.data, l.data, (size_t)l.len * size);
    return r;
}

static void hp_list_reserve(hp_list *l, size_t size) {
    if (l->len < l->cap) return;
    if (l->cap > INT64_MAX / 2 / (int64_t)size) hp_panic("list too large");
    hp_unique(l->data);
    int64_t cap = l->cap ? l->cap * 2 : 4;
    void *data = hp_block((size_t)cap * size);
    if (l->len) memcpy(data, l->data, (size_t)l->len * size);
    hp_block_free(l->data);
    l->data = data;
    l->cap = cap;
}

static hp_list hp_slice(hp_list l, bool has_start, int64_t start, bool has_end, int64_t end,
                        size_t size) {
    if (!has_start) start = 0;
    else if (start < 0) start += l.len;
    if (!has_end) end = l.len;
    else if (end < 0) end += l.len;
    if (start < 0 || end > l.len || start > end) hp_panic("slice out of range");
    hp_list r = hp_list_new(end - start, size);
    if (end > start) memcpy(r.data, (char *)l.data + (size_t)start * size, (size_t)(end - start) * size);
    return r;
}

/* String methods. Strings are UTF-8 bytes; offsets and lengths count bytes. */

static int64_t hp_str_find(hp_str s, hp_str needle, int64_t from) {
    if (needle.len == 0) return from <= s.len ? from : -1;
    for (int64_t i = from; i + needle.len <= s.len; i++) {
        if (memcmp(s.ptr + i, needle.ptr, (size_t)needle.len) == 0) return i;
    }
    return -1;
}

static bool hp_str_contains(hp_str s, hp_str needle) {
    return hp_str_find(s, needle, 0) >= 0;
}

static bool hp_str_starts_with(hp_str s, hp_str p) {
    return p.len <= s.len && memcmp(s.ptr, p.ptr, (size_t)p.len) == 0;
}

static bool hp_str_ends_with(hp_str s, hp_str p) {
    return p.len <= s.len && memcmp(s.ptr + s.len - p.len, p.ptr, (size_t)p.len) == 0;
}

static int64_t hp_str_index_of(hp_str s, hp_str needle) {
    return hp_str_find(s, needle, 0);
}

static hp_str hp_str_trim(hp_str s) {
    int64_t a = 0, b = s.len;
    while (a < b && (s.ptr[a] == ' ' || (s.ptr[a] >= '\t' && s.ptr[a] <= '\r'))) a++;
    while (b > a && (s.ptr[b - 1] == ' ' || (s.ptr[b - 1] >= '\t' && s.ptr[b - 1] <= '\r'))) b--;
    return hp_str_view(s, a, b - a);
}

/* Only ASCII letters change case. */
static hp_str hp_str_upper(hp_str s) {
    hp_str r = hp_str_new((size_t)s.len);
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        ((char *)r.ptr)[i] = (c >= 'a' && c <= 'z') ? (char)(c - 32) : c;
    }
    return r;
}

static hp_str hp_str_lower(hp_str s) {
    hp_str r = hp_str_new((size_t)s.len);
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        ((char *)r.ptr)[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
    }
    return r;
}

static hp_str hp_str_replace(hp_str s, hp_str from, hp_str to) {
    int64_t count = 0;
    if (from.len > 0) {
        for (int64_t i = hp_str_find(s, from, 0); i >= 0; i = hp_str_find(s, from, i + from.len)) count++;
    }
    if (count == 0) {
        hp_str_retain(s);
        return s;
    }
    hp_str r = hp_str_new((size_t)(s.len + count * (to.len - from.len)));
    char *out = (char *)r.ptr;
    int64_t pos = 0;
    for (int64_t i = hp_str_find(s, from, 0); i >= 0; i = hp_str_find(s, from, pos)) {
        memcpy(out, s.ptr + pos, (size_t)(i - pos));
        out += i - pos;
        memcpy(out, to.ptr, (size_t)to.len);
        out += to.len;
        pos = i + from.len;
    }
    memcpy(out, s.ptr + pos, (size_t)(s.len - pos));
    return r;
}

static hp_str hp_str_repeat(hp_str s, int64_t n) {
    if (n < 0) hp_panic("repeat: negative count");
    if (s.len != 0 && n > INT64_MAX / 2 / s.len) hp_panic("repeat: string too large");
    hp_str r = hp_str_new((size_t)(s.len * n));
    for (int64_t i = 0; i < n; i++) memcpy((char *)r.ptr + i * s.len, s.ptr, (size_t)s.len);
    return r;
}

/* Reverses by character, so UTF-8 sequences stay whole. */
static hp_str hp_str_reverse(hp_str s) {
    hp_str r = hp_str_new((size_t)s.len);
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

static void hp_str_push(hp_list *l, hp_str part) {
    hp_list_reserve(l, sizeof(hp_str));
    ((hp_str *)l->data)[l->len++] = part;
}

/* An empty separator splits into characters (one UTF-8 sequence each). */
static hp_list hp_str_split(hp_str s, hp_str sep) {
    hp_list l = {0, 0, NULL};
    if (sep.len == 0) {
        for (int64_t i = 0; i < s.len;) {
            int64_t n = 1;
            while (i + n < s.len && ((unsigned char)s.ptr[i + n] & 0xC0) == 0x80) n++;
            hp_str_push(&l, hp_str_view(s, i, n));
            i += n;
        }
        return l;
    }
    int64_t pos = 0;
    for (int64_t i = hp_str_find(s, sep, 0); i >= 0; i = hp_str_find(s, sep, pos)) {
        hp_str_push(&l, hp_str_view(s, pos, i - pos));
        pos = i + sep.len;
    }
    hp_str_push(&l, hp_str_view(s, pos, s.len - pos));
    return l;
}

static hp_str hp_str_join(hp_list l, hp_str sep) {
    hp_str *parts = l.data;
    int64_t total = l.len > 1 ? sep.len * (l.len - 1) : 0;
    for (int64_t i = 0; i < l.len; i++) total += parts[i].len;
    hp_str r = hp_str_new((size_t)total);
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

static double hp_math_sqrt(double x) { return sqrt(x); }
static double hp_math_sin(double x) { return sin(x); }
static double hp_math_cos(double x) { return cos(x); }
static double hp_math_tan(double x) { return tan(x); }
static double hp_math_asin(double x) { return asin(x); }
static double hp_math_acos(double x) { return acos(x); }
static double hp_math_atan(double x) { return atan(x); }
static double hp_math_exp(double x) { return exp(x); }
static double hp_math_ln(double x) { return log(x); }
static double hp_math_log10(double x) { return log10(x); }
static double hp_math_log2(double x) { return log2(x); }
static double hp_math_floor(double x) { return floor(x); }
static double hp_math_ceil(double x) { return ceil(x); }
static double hp_math_round(double x) { return round(x); }
static double hp_math_trunc(double x) { return trunc(x); }
static double hp_math_atan2(double y, double x) { return atan2(y, x); }
static double hp_math_pow(double x, double y) { return pow(x, y); }
static double hp_math_hypot(double x, double y) { return hypot(x, y); }
static double hp_math_abs(double x) { return fabs(x); }
static double hp_math_min(double a, double b) { return (a != a || b != b) ? NAN : (a < b ? a : b); }
static double hp_math_max(double a, double b) { return (a != a || b != b) ? NAN : (a > b ? a : b); }
static double hp_math_clamp(double x, double lo, double hi) {
    if (lo > hi) hp_panic("clamp: the lower bound is above the upper bound");
    return hp_math_min(hp_math_max(x, lo), hi);
}
static int64_t hp_math_abs_int(int64_t x) {
    if (x == INT64_MIN) hp_panic("integer overflow in abs");
    return x < 0 ? -x : x;
}
static int64_t hp_math_min_int(int64_t a, int64_t b) { return a < b ? a : b; }
static int64_t hp_math_max_int(int64_t a, int64_t b) { return a > b ? a : b; }
static int64_t hp_math_clamp_int(int64_t x, int64_t lo, int64_t hi) {
    if (lo > hi) hp_panic("clamp: the lower bound is above the upper bound");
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
} hp_obj;

static void hp_retain(void *p) {
    if (p) ((hp_obj *)p)->strong++;
}

static void hp_release(void *p) {
    if (!p) return;
    hp_obj *o = p;
    if (--o->strong > 0) return;
    o->strong = INT64_MAX / 2; /* `deinit` may retain and release `self` */
    o->destroy(p);
    o->strong = 0;
    if (o->weak == 0) free(p);
}

static void hp_weak_retain(void *p) {
    if (p) ((hp_obj *)p)->weak++;
}

static void hp_weak_release(void *p) {
    if (!p) return;
    hp_obj *o = p;
    if (--o->weak == 0 && o->strong == 0) free(p);
}

/* ---- Functions as values ----------------------------------------------------
 * A lambda, or a function used as a value, is a function pointer and the environment it was closed over: a counted
 * object (a `hp_obj` followed by the captured values) or NULL when it captured nothing. The pointer is kept as a
 * generic function pointer and cast back to its real type to call it. The function takes the environment first. */

typedef struct {
    void (*call)(void);
    void *env;
} hp_closure;

/* ---- int: overflow and division by zero stop the program --------------- */

static int64_t hp_add(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_add_overflow(a, b, &r)) hp_panic("integer overflow in `+`");
    return r;
}

static int64_t hp_sub(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_sub_overflow(a, b, &r)) hp_panic("integer overflow in `-`");
    return r;
}

static int64_t hp_mul(int64_t a, int64_t b) {
    int64_t r;
    if (__builtin_mul_overflow(a, b, &r)) hp_panic("integer overflow in `*`");
    return r;
}

static int64_t hp_div(int64_t a, int64_t b) {
    if (b == 0) hp_panic("division by zero");
    if (a == INT64_MIN && b == -1) hp_panic("integer overflow in `/`");
    return a / b;
}

static int64_t hp_rem(int64_t a, int64_t b) {
    if (b == 0) hp_panic("division by zero in `%`");
    if (b == -1) return 0;
    return a % b;
}

static int64_t hp_neg(int64_t a) {
    if (a == INT64_MIN) hp_panic("integer overflow in `-`");
    return -a;
}

static int64_t hp_pow(int64_t base, int64_t exp) {
    if (exp < 0) hp_panic("negative exponent in `**` on int");
    int64_t result = 1;
    while (exp > 0) {
        if (exp & 1) result = hp_mul(result, base);
        exp >>= 1;
        if (exp > 0) {
            if (__builtin_mul_overflow(base, base, &base)) hp_panic("integer overflow in `**`");
        }
    }
    return result;
}

static int64_t hp_shl(int64_t a, int64_t b) {
    if (b < 0 || b > 63) hp_panic("shift amount must be between 0 and 63");
    return (int64_t)((uint64_t)a << b);
}

static int64_t hp_shr(int64_t a, int64_t b) {
    if (b < 0 || b > 63) hp_panic("shift amount must be between 0 and 63");
    return a >> b;
}

static int64_t hp_float_to_int(double value) {
    if (isnan(value)) hp_panic("cannot convert NaN to int");
    double truncated = trunc(value);
    if (truncated < -9223372036854775808.0 || truncated >= 9223372036854775808.0) {
        hp_panic("float too large to convert to int");
    }
    return (int64_t)truncated;
}

/* ---- Strings ------------------------------------------------------------ */

static hp_str hp_concat(hp_str a, hp_str b) {
    hp_str r = hp_str_new((size_t)(a.len + b.len));
    if (a.len) memcpy((char *)r.ptr, a.ptr, (size_t)a.len);
    if (b.len) memcpy((char *)r.ptr + a.len, b.ptr, (size_t)b.len);
    return r;
}

static int hp_str_cmp(hp_str a, hp_str b) {
    int64_t n = a.len < b.len ? a.len : b.len;
    int c = n ? memcmp(a.ptr, b.ptr, (size_t)n) : 0;
    if (c != 0) return c;
    return (a.len > b.len) - (a.len < b.len);
}

static bool hp_str_eq(hp_str a, hp_str b) {
    return a.len == b.len && (a.len == 0 || memcmp(a.ptr, b.ptr, (size_t)a.len) == 0);
}

/* ---- Maps and sets --------------------------------------------------------
 * One C type for every `map[K, V]` and `set[T]`: the entries live in two
 * arrays in the order they were added (keys, values), and an open-addressing
 * table of entry numbers finds them by key. A set has no values. Keys are
 * `int`, `bool` or `string`. Like lists, maps are copied by the compiler
 * (hp_clone_*) when a variable is read as a value. */

typedef struct {
    int64_t len;
    int64_t cap;
    void *keys;
    void *vals;
    int64_t *index; /* entry number + 1, or 0 for an empty slot */
    int64_t icap;   /* a power of two, or 0 */
} hp_map;

enum { HP_K_INT, HP_K_BOOL, HP_K_STR };

static uint64_t hp_hash(int kind, const void *key) {
    if (kind == HP_K_INT) {
        uint64_t x = *(const uint64_t *)key;
        x ^= x >> 33;
        x *= 0xff51afd7ed558ccdULL;
        x ^= x >> 33;
        return x;
    }
    if (kind == HP_K_BOOL) return *(const bool *)key;
    hp_str s = *(const hp_str *)key;
    uint64_t h = 1469598103934665603ULL;
    for (int64_t i = 0; i < s.len; i++) {
        h ^= (unsigned char)s.ptr[i];
        h *= 1099511628211ULL;
    }
    return h;
}

static bool hp_key_eq(int kind, const void *a, const void *b) {
    if (kind == HP_K_INT) return *(const int64_t *)a == *(const int64_t *)b;
    if (kind == HP_K_BOOL) return *(const bool *)a == *(const bool *)b;
    return hp_str_eq(*(const hp_str *)a, *(const hp_str *)b);
}

static int64_t hp_map_find(hp_map m, int kind, size_t ks, const void *key) {
    if (!m.icap) return -1;
    uint64_t mask = (uint64_t)m.icap - 1;
    uint64_t i = hp_hash(kind, key) & mask;
    for (;;) {
        int64_t e = m.index[i];
        if (e == 0) return -1;
        if (hp_key_eq(kind, (char *)m.keys + (size_t)(e - 1) * ks, key)) return e - 1;
        i = (i + 1) & mask;
    }
}

/* Rebuilds the table for the first `m->len` entries, with room for `want` entries. */
static void hp_map_reindex(hp_map *m, int kind, size_t ks, int64_t want) {
    int64_t icap = 8;
    while (icap < want * 2) icap *= 2;
    free(m->index);
    m->index = hp_alloc((size_t)icap * sizeof(int64_t));
    memset(m->index, 0, (size_t)icap * sizeof(int64_t));
    m->icap = icap;
    uint64_t mask = (uint64_t)icap - 1;
    for (int64_t e = 0; e < m->len; e++) {
        uint64_t i = hp_hash(kind, (char *)m->keys + (size_t)e * ks) & mask;
        while (m->index[i]) i = (i + 1) & mask;
        m->index[i] = e + 1;
    }
}

/* The value slot of `key`, adding the key when it is new. */
static void *hp_map_slot(hp_map *m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = hp_map_find(*m, kind, ks, key);
    if (e < 0) {
        hp_unique(m->keys);
        if (m->len == m->cap) {
            int64_t cap = m->cap ? m->cap * 2 : 4;
            void *keys = hp_block((size_t)cap * ks);
            if (m->len) memcpy(keys, m->keys, (size_t)m->len * ks);
            hp_block_free(m->keys);
            m->keys = keys;
            if (vs) {
                void *vals = hp_alloc((size_t)cap * vs);
                if (m->len) memcpy(vals, m->vals, (size_t)m->len * vs);
                free(m->vals);
                m->vals = vals;
            }
            m->cap = cap;
        }
        /* The map keeps its own count of a string key. */
        if (kind == HP_K_STR) hp_str_retain(*(const hp_str *)key);
        if ((m->len + 1) * 2 > m->icap) hp_map_reindex(m, kind, ks, m->len + 1);
        e = m->len++;
        memcpy((char *)m->keys + (size_t)e * ks, key, ks);
        /* A new value starts as zeros: no object, so assigning to it releases nothing. */
        if (vs) memset((char *)m->vals + (size_t)e * vs, 0, vs);
        uint64_t mask = (uint64_t)m->icap - 1;
        uint64_t i = hp_hash(kind, key) & mask;
        while (m->index[i]) i = (i + 1) & mask;
        m->index[i] = e + 1;
    }
    return vs ? (char *)m->vals + (size_t)e * vs : NULL;
}

static void *hp_map_at(hp_map m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = hp_map_find(m, kind, ks, key);
    if (e < 0) hp_panic("key not found in map");
    return (char *)m.vals + (size_t)e * vs;
}

static bool hp_map_remove(hp_map *m, int kind, size_t ks, size_t vs, const void *key) {
    int64_t e = hp_map_find(*m, kind, ks, key);
    if (e < 0) return false;
    hp_unique(m->keys);
    if (kind == HP_K_STR) hp_str_release(((hp_str *)m->keys)[e]);
    int64_t after = m->len - e - 1;
    if (after) {
        memmove((char *)m->keys + (size_t)e * ks, (char *)m->keys + (size_t)(e + 1) * ks, (size_t)after * ks);
        if (vs) memmove((char *)m->vals + (size_t)e * vs, (char *)m->vals + (size_t)(e + 1) * vs, (size_t)after * vs);
    }
    m->len--;
    hp_map_reindex(m, kind, ks, m->len);
    return true;
}

/* A copy with buffers of its own; the compiler takes care of the values. */
static hp_map hp_map_copy(hp_map m, int kind, size_t ks, size_t vs) {
    if (m.len == 0) return (hp_map){0};
    hp_map r = {m.len, m.len, hp_block((size_t)m.len * ks), NULL, NULL, 0};
    memcpy(r.keys, m.keys, (size_t)m.len * ks);
    if (kind == HP_K_STR) {
        for (int64_t i = 0; i < m.len; i++) hp_str_retain(((hp_str *)m.keys)[i]);
    }
    if (vs) {
        r.vals = hp_alloc((size_t)m.len * vs);
        if (m.len) memcpy(r.vals, m.vals, (size_t)m.len * vs);
    }
    hp_map_reindex(&r, kind, ks, m.len);
    return r;
}

/* Frees the buffers of a map whose last count is gone; its values were released already. */
static void hp_map_free(hp_map m, int kind) {
    if (kind == HP_K_STR) {
        for (int64_t i = 0; i < m.len; i++) hp_str_release(((hp_str *)m.keys)[i]);
    }
    hp_block_free(m.keys);
    free(m.vals);
    free(m.index);
}

static void hp_put_int(hp_buf *b, int64_t value) {
    char buffer[32];
    int len = snprintf(buffer, sizeof buffer, "%" PRId64, value);
    hp_buf_add(b, buffer, (size_t)len);
}

static hp_str hp_int_str(int64_t value) {
    hp_buf b = {0};
    hp_put_int(&b, value);
    return hp_buf_done(&b);
}

/* The shortest text that reads back as the same float, written like Python
 * does: fixed notation for exponents from -4 to 15 (0.1, 100.0), scientific
 * otherwise (1e+21, 1.5e-07). There is always a `.` or an exponent, so a
 * float never looks like an int. */
static void hp_put_float(hp_buf *b, double value) {
    if (isnan(value) || isinf(value)) {
        hp_put_lit(b, isnan(value) ? "nan" : value > 0 ? "inf" : "-inf");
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
    hp_buf_add(b, buffer, (size_t)len);
}

static hp_str hp_float_str(double value) {
    hp_buf b = {0};
    hp_put_float(&b, value);
    return hp_buf_done(&b);
}

static void hp_put_bool(hp_buf *b, bool value) { hp_put_lit(b, value ? "true" : "false"); }

static hp_str hp_bool_str(bool value) {
    return value ? HP_STR("true") : HP_STR("false");
}

/* ---- Input and output ----------------------------------------------------- */

static void hp_write(hp_str text) {
    fwrite(text.ptr, 1, (size_t)text.len, stdout);
}

/* Writes what was built, then frees it. */
static void hp_buf_print(hp_buf *b) {
    fwrite(b->data, 1, (size_t)b->len, stdout);
    hp_block_free(b->data);
}

/* One line from a stream, without its line break; `*any` tells whether anything was read. */
static hp_str hp_read_line(FILE *f, bool *any) {
    hp_buf b = {0};
    int c;
    *any = false;
    while ((c = getc(f)) != EOF) {
        *any = true;
        if (c == '\n') break;
        char ch = (char)c;
        hp_buf_add(&b, &ch, 1);
    }
    if (b.len > 0 && b.data[b.len - 1] == '\r') b.len--;
    return hp_buf_done(&b);
}

/* One line from standard input, without its line break; "" at end of input. */
static hp_str hp_input(hp_str prompt) {
    hp_write(prompt);
    fflush(stdout);
    bool any;
    return hp_read_line(stdin, &any);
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

typedef struct { bool ok; hp_str value; hp_str error; } hp_try_str;
typedef struct { bool ok; hp_str error; } hp_try_void;
typedef struct { bool ok; hp_list value; hp_str error; } hp_try_list;
typedef struct { bool ok; int64_t value; hp_str error; } hp_try_int;
typedef struct { bool ok; double value; hp_str error; } hp_try_float;

/* A C string the caller frees. */
static char *hp_cstr(hp_str s) {
    char *p = hp_alloc((size_t)s.len + 1);
    memcpy(p, s.ptr, (size_t)s.len);
    p[s.len] = '\0';
    return p;
}

#ifdef _WIN32
/* UTF-8 to UTF-16, for the wide functions of the C runtime; the caller frees it. */
static wchar_t *hp_wide(hp_str s) {
    wchar_t *w = hp_alloc(((size_t)s.len + 1) * sizeof(wchar_t));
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
static hp_str hp_narrow(const wchar_t *w) {
    size_t len = wcslen(w);
    char *p = hp_alloc(len * 3 + 1); /* freed below, once the length is known */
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
    hp_str r = hp_copy(p, n);
    free(p);
    return r;
}

static FILE *hp_open(hp_str path, const char *mode) {
    wchar_t wmode[4] = {0};
    for (int i = 0; i < 3 && mode[i]; i++) wmode[i] = (wchar_t)mode[i];
    wchar_t *w = hp_wide(path);
    FILE *f = _wfopen(w, wmode);
    free(w);
    return f;
}

static bool hp_sys_exists(hp_str path) {
    struct _stat64 st;
    wchar_t *w = hp_wide(path);
    bool found = _wstat64(w, &st) == 0;
    free(w);
    return found;
}

/* Like POSIX remove(): a file, or an empty directory. */
static int hp_sys_remove(hp_str path) {
    wchar_t *w = hp_wide(path);
    struct _stat64 st;
    int r = _wstat64(w, &st) == 0 && (st.st_mode & _S_IFDIR) ? _wrmdir(w) : _wremove(w);
    free(w);
    return r;
}

static int hp_sys_mkdir(hp_str path) {
    wchar_t *w = hp_wide(path);
    int r = _wmkdir(w);
    free(w);
    return r;
}
#else
static FILE *hp_open(hp_str path, const char *mode) {
    char *c = hp_cstr(path);
    FILE *f = fopen(c, mode);
    free(c);
    return f;
}

static bool hp_sys_exists(hp_str path) {
    struct stat st;
    char *c = hp_cstr(path);
    bool found = stat(c, &st) == 0;
    free(c);
    return found;
}

static int hp_sys_remove(hp_str path) {
    char *c = hp_cstr(path);
    int r = remove(c);
    free(c);
    return r;
}

static int hp_sys_mkdir(hp_str path) {
    char *c = hp_cstr(path);
    int r = mkdir(c, 0777);
    free(c);
    return r;
}
#endif

/* "cannot <what> <path>: <reason>" */
static hp_str hp_os_error(const char *what, hp_str path) {
    const char *reason = strerror(errno);
    hp_buf b = {0};
    hp_put_lit(&b, "cannot ");
    hp_put_lit(&b, what);
    hp_put_lit(&b, " ");
    hp_put_str(&b, path);
    hp_put_lit(&b, ": ");
    hp_put_lit(&b, reason);
    return hp_buf_done(&b);
}

/* ---- Secrets ---------------------------------------------------------------
 * A secret is a counted string whose buffer is overwritten when the last count goes. Best effort: what was copied
 * out of it by other means (bytes written elsewhere) is not wiped. */

static hp_str hp_secrets_wrap(hp_str s) {
    if (s.len == 0) return HP_STR("");
    hp_str r = hp_str_new((size_t)s.len);
    memcpy((char *)r.ptr, s.ptr, (size_t)s.len);
    hp_hdr_of((void *)r.ptr)->wipe = s.len;
    return r;
}

static hp_try_str hp_secrets_get(hp_str name) {
    char *c = hp_cstr(name);
    const char *v = getenv(c);
    free(c);
    if (!v) {
        hp_buf b = {0};
        hp_put_lit(&b, "the secret `");
        hp_put_str(&b, name);
        hp_put_lit(&b, "` is not set in the environment");
        return (hp_try_str){false, {"", 0, NULL}, hp_buf_done(&b)};
    }
    hp_str text = {v, (int64_t)strlen(v), NULL};
    return (hp_try_str){true, hp_secrets_wrap(text), {"", 0, NULL}};
}

/* ---- std.env ---------------------------------------------------------------- */

static int hp_argc = 0;
static char **hp_argv = NULL;
static void hp_set_args(int argc, char **argv) {
    hp_argc = argc;
    hp_argv = argv;
}

/* The variable's value, or not ok when it is not set. */
static hp_try_str hp_env_get(hp_str name) {
    char *c = hp_cstr(name);
    const char *v = getenv(c);
    free(c);
    if (!v) return (hp_try_str){false, {"", 0, NULL}, {"", 0, NULL}};
    return (hp_try_str){true, hp_copy(v, strlen(v)), {"", 0, NULL}};
}

static bool hp_env_has(hp_str name) {
    char *c = hp_cstr(name);
    bool found = getenv(c) != NULL;
    free(c);
    return found;
}

static void hp_env_set(hp_str name, hp_str value) {
    char *n = hp_cstr(name);
    char *v = hp_cstr(value);
#ifdef _WIN32
    _putenv_s(n, v);
#else
    setenv(n, v, 1);
#endif
    free(n);
    free(v);
}

/* The arguments the program was started with, without its own name. */
static hp_list hp_env_args(void) {
    hp_list l = {0, 0, NULL};
    for (int i = 1; i < hp_argc; i++) hp_str_push(&l, hp_copy(hp_argv[i], strlen(hp_argv[i])));
    return l;
}

/* Reading numbers from text (std.strings). The whole text must be the number: no spaces, no `0x`, no `inf`. */
static hp_try_int hp_strings_parse_int(hp_str s) {
    hp_try_int none = {false, 0, {"", 0, NULL}};
    int64_t i = 0;
    bool negative = false;
    if (i < s.len && (s.ptr[i] == '-' || s.ptr[i] == '+')) negative = s.ptr[i++] == '-';
    if (i >= s.len) return none;
    uint64_t limit = negative ? (uint64_t)INT64_MAX + 1 : (uint64_t)INT64_MAX;
    uint64_t n = 0;
    for (; i < s.len; i++) {
        if (s.ptr[i] < '0' || s.ptr[i] > '9') return none;
        uint64_t d = (uint64_t)(s.ptr[i] - '0');
        if (n > (limit - d) / 10) return none;
        n = n * 10 + d;
    }
    int64_t value = negative ? (int64_t)(0 - n) : (int64_t)n;
    return (hp_try_int){true, value, {"", 0, NULL}};
}

static hp_try_float hp_strings_parse_float(hp_str s) {
    hp_try_float none = {false, 0.0, {"", 0, NULL}};
    if (s.len == 0) return none;
    for (int64_t i = 0; i < s.len; i++) {
        char c = s.ptr[i];
        bool ok = (c >= '0' && c <= '9') || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E';
        if (!ok) return none;
    }
    char *text = hp_cstr(s);
    char *end = NULL;
    double value = strtod(text, &end);
    bool whole = end != text && *end == '\0';
    free(text);
    if (!whole || value != value || value > 1.7976931348623157e308 || value < -1.7976931348623157e308) return none;
    return (hp_try_float){true, value, {"", 0, NULL}};
}

/* The character for a Unicode code point, or not ok for a surrogate or a value past U+10FFFF. */
static hp_try_str hp_strings_from_code(int64_t code) {
    hp_try_str none = {false, {"", 0, NULL}, {"", 0, NULL}};
    if (code < 0 || code > 0x10FFFF || (code >= 0xD800 && code <= 0xDFFF)) return none;
    char out[4];
    size_t n;
    if (code < 0x80) {
        out[0] = (char)code;
        n = 1;
    } else if (code < 0x800) {
        out[0] = (char)(0xC0 | (code >> 6));
        out[1] = (char)(0x80 | (code & 0x3F));
        n = 2;
    } else if (code < 0x10000) {
        out[0] = (char)(0xE0 | (code >> 12));
        out[1] = (char)(0x80 | ((code >> 6) & 0x3F));
        out[2] = (char)(0x80 | (code & 0x3F));
        n = 3;
    } else {
        out[0] = (char)(0xF0 | (code >> 18));
        out[1] = (char)(0x80 | ((code >> 12) & 0x3F));
        out[2] = (char)(0x80 | ((code >> 6) & 0x3F));
        out[3] = (char)(0x80 | (code & 0x3F));
        n = 4;
    }
    return (hp_try_str){true, hp_copy(out, n), {"", 0, NULL}};
}

/* The code point of the first character, or not ok for an empty or invalid text. */
static hp_try_int hp_strings_code(hp_str s) {
    hp_try_int none = {false, 0, {"", 0, NULL}};
    if (s.len == 0) return none;
    const unsigned char *p = (const unsigned char *)s.ptr;
    int64_t n = p[0] < 0x80 ? 1 : (p[0] >> 5) == 6 ? 2 : (p[0] >> 4) == 14 ? 3 : (p[0] >> 3) == 30 ? 4 : 0;
    if (n == 0 || n > s.len) return none;
    int64_t code = n == 1 ? p[0] : p[0] & (0xFF >> (n + 1));
    for (int64_t i = 1; i < n; i++) {
        if ((p[i] & 0xC0) != 0x80) return none;
        code = (code << 6) | (p[i] & 0x3F);
    }
    return (hp_try_int){true, code, {"", 0, NULL}};
}

/* Takes the same time whatever the bytes are, when the lengths match. */
static bool hp_secrets_equal(hp_str a, hp_str b) {
    if (a.len != b.len) return false;
    unsigned char diff = 0;
    for (int64_t i = 0; i < a.len; i++) diff |= (unsigned char)a.ptr[i] ^ (unsigned char)b.ptr[i];
    return diff == 0;
}

static void hp_io_stdout_write(hp_str s) { fwrite(s.ptr, 1, (size_t)s.len, stdout); }
static void hp_io_stdout_flush(void) { fflush(stdout); }
static void hp_io_stderr_write(hp_str s) {
    fflush(stdout);
    fwrite(s.ptr, 1, (size_t)s.len, stderr);
}

/* A line without its line break; not ok at the end of input. */
static hp_try_str hp_io_stdin_read_line(void) {
    fflush(stdout);
    bool any;
    hp_str line = hp_read_line(stdin, &any);
    if (!any) return (hp_try_str){false, {"", 0, NULL}, {"", 0, NULL}};
    return (hp_try_str){true, line, {"", 0, NULL}};
}

static hp_str hp_read_stream(FILE *f) {
    hp_buf b = {0};
    char chunk[4096];
    size_t n;
    while ((n = fread(chunk, 1, sizeof chunk, f)) > 0) hp_buf_add(&b, chunk, n);
    return hp_buf_done(&b);
}

static hp_str hp_io_stdin_read_all(void) {
    fflush(stdout);
    return hp_read_stream(stdin);
}

static hp_try_str hp_fs_read(hp_str path) {
    FILE *f = hp_open(path, "rb");
    if (!f) return (hp_try_str){false, {"", 0, NULL}, hp_os_error("read", path)};
    hp_str text = hp_read_stream(f);
    bool failed = ferror(f);
    fclose(f);
    if (failed) {
        hp_str_release(text);
        return (hp_try_str){false, {"", 0, NULL}, hp_os_error("read", path)};
    }
    return (hp_try_str){true, text, {"", 0, NULL}};
}

static hp_try_void hp_fs_put(hp_str path, hp_str text, const char *mode, const char *what) {
    FILE *f = hp_open(path, mode);
    if (!f) return (hp_try_void){false, hp_os_error(what, path)};
    size_t n = fwrite(text.ptr, 1, (size_t)text.len, f);
    if (fclose(f) != 0 || n != (size_t)text.len) return (hp_try_void){false, hp_os_error(what, path)};
    return (hp_try_void){true, {"", 0, NULL}};
}

static hp_try_void hp_fs_write(hp_str path, hp_str text) { return hp_fs_put(path, text, "wb", "write"); }
static hp_try_void hp_fs_append(hp_str path, hp_str text) { return hp_fs_put(path, text, "ab", "append to"); }

static bool hp_fs_exists(hp_str path) {
    return hp_sys_exists(path);
}

static hp_try_void hp_fs_remove(hp_str path) {
    if (hp_sys_remove(path) != 0) return (hp_try_void){false, hp_os_error("remove", path)};
    return (hp_try_void){true, {"", 0, NULL}};
}

static hp_try_void hp_fs_mkdir(hp_str path) {
    if (hp_sys_mkdir(path) != 0) return (hp_try_void){false, hp_os_error("create the directory", path)};
    return (hp_try_void){true, {"", 0, NULL}};
}

static int hp_str_sort(const void *a, const void *b) {
    return hp_str_cmp(*(const hp_str *)a, *(const hp_str *)b);
}

/* The names in a directory, sorted, without `.` and `..`. */
static hp_try_list hp_fs_list(hp_str path) {
#ifdef _WIN32
    hp_str pattern = hp_concat(path, HP_STR("\\*"));
    wchar_t *wide = hp_wide(pattern);
    hp_str_release(pattern);
    struct _wfinddata64_t found;
    intptr_t h = _wfindfirst64(wide, &found);
    free(wide);
    if (h == -1) return (hp_try_list){false, {0, 0, NULL}, hp_os_error("list", path)};
    hp_list l = {0, 0, NULL};
    do {
        if (wcscmp(found.name, L".") == 0 || wcscmp(found.name, L"..") == 0) continue;
        hp_str_push(&l, hp_narrow(found.name));
    } while (_wfindnext64(h, &found) == 0);
    _findclose(h);
#else
    char *c = hp_cstr(path);
    DIR *d = opendir(c);
    free(c);
    if (!d) return (hp_try_list){false, {0, 0, NULL}, hp_os_error("list", path)};
    hp_list l = {0, 0, NULL};
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        hp_str_push(&l, hp_copy(e->d_name, strlen(e->d_name)));
    }
    closedir(d);
#endif
    if (l.len > 1) qsort(l.data, (size_t)l.len, sizeof(hp_str), hp_str_sort);
    return (hp_try_list){true, l, {"", 0, NULL}};
}

/* ---- Indexing strings and formats ------------------------------------------ */

static bool hp_str_boundary(hp_str s, int64_t i) {
    return i <= 0 || i >= s.len || ((unsigned char)s.ptr[i] & 0xC0) != 0x80;
}

/* The character that starts at byte `i`; a negative `i` counts from the end. */
static hp_str hp_str_at(hp_str s, int64_t i) {
    int64_t at = i < 0 ? i + s.len : i;
    if (at < 0 || at >= s.len) hp_panic("string index out of range");
    if (!hp_str_boundary(s, at)) hp_panic("string index in the middle of a character");
    int64_t n = 1;
    while (at + n < s.len && ((unsigned char)s.ptr[at + n] & 0xC0) == 0x80) n++;
    return hp_str_view(s, at, n);
}

static hp_str hp_str_slice(hp_str s, bool has_start, int64_t start, bool has_end, int64_t end) {
    if (!has_start) start = 0;
    else if (start < 0) start += s.len;
    if (!has_end) end = s.len;
    else if (end < 0) end += s.len;
    if (start < 0 || end > s.len || start > end) hp_panic("slice out of range");
    if (!hp_str_boundary(s, start) || !hp_str_boundary(s, end)) {
        hp_panic("slice in the middle of a character");
    }
    return hp_str_view(s, start, end - start);
}

static hp_str hp_fmt_fixed(double x, int64_t digits) {
    int n = snprintf(NULL, 0, "%.*f", (int)digits, x);
    char *p = hp_alloc((size_t)n + 1);
    snprintf(p, (size_t)n + 1, "%.*f", (int)digits, x);
    hp_str r = hp_copy(p, (size_t)n);
    free(p);
    return r;
}

static hp_str hp_fmt_radix(int64_t x, int64_t base, bool upper) {
    const char *digits = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    char buf[72];
    int pos = 72;
    uint64_t m = x < 0 ? (uint64_t)0 - (uint64_t)x : (uint64_t)x;
    do {
        buf[--pos] = digits[m % (uint64_t)base];
        m /= (uint64_t)base;
    } while (m);
    if (x < 0) buf[--pos] = '-';
    return hp_copy(buf + pos, (size_t)(72 - pos));
}

static int64_t hp_str_chars(hp_str s) {
    int64_t n = 0;
    for (int64_t i = 0; i < s.len; i++) n += ((unsigned char)s.ptr[i] & 0xC0) != 0x80;
    return n;
}

/* Pads to `width` characters with `fill`: align 0 left, 1 right, 2 centre. */
static hp_str hp_fmt_pad(hp_str s, int64_t width, int64_t align, hp_str fill) {
    int64_t missing = width - hp_str_chars(s);
    if (missing <= 0) {
        hp_str_retain(s);
        return s;
    }
    int64_t before = align == 1 ? missing : align == 2 ? missing / 2 : 0;
    int64_t after = missing - before;
    hp_str r = hp_str_new((size_t)(s.len + missing * fill.len));
    char *out = (char *)r.ptr;
    for (int64_t i = 0; i < before; i++, out += fill.len) memcpy(out, fill.ptr, (size_t)fill.len);
    memcpy(out, s.ptr, (size_t)s.len);
    out += s.len;
    for (int64_t i = 0; i < after; i++, out += fill.len) memcpy(out, fill.ptr, (size_t)fill.len);
    return r;
}

/* Zeros after the sign: -0042. */
static hp_str hp_fmt_zero(hp_str s, int64_t width) {
    int64_t missing = width - s.len;
    if (missing <= 0) {
        hp_str_retain(s);
        return s;
    }
    int64_t sign = s.len > 0 && s.ptr[0] == '-';
    hp_str r = hp_str_new((size_t)width);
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
static void hp_dur_part(char *buf, size_t size, uint64_t whole, uint64_t fraction, int digits,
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
static void hp_put_dur(hp_buf *b, int64_t d) {
    if (d == 0) {
        hp_put_lit(b, "0s");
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
        hp_dur_part(out, left, u, 0, 0, "ns");
    } else if (u < 1000000) {
        hp_dur_part(out, left, u / 1000, u % 1000, 3, "us");
    } else if (u < 1000000000) {
        hp_dur_part(out, left, u / 1000000, u % 1000000, 6, "ms");
    } else {
        uint64_t s = u / 1000000000, ns = u % 1000000000;
        uint64_t h = s / 3600, m = s % 3600 / 60;
        s %= 60;
        int n = 0;
        if (h) n += snprintf(out + n, left - (size_t)n, "%" PRIu64 "h", h);
        if (m || (h && (s || ns))) n += snprintf(out + n, left - (size_t)n, "%" PRIu64 "min", m);
        if (s || ns) hp_dur_part(out + n, left - (size_t)n, s, ns, 9, "s");
    }
    hp_put_lit(b, buf);
}

static hp_str hp_dur_str(int64_t d) {
    hp_buf b = {0};
    hp_put_dur(&b, d);
    return hp_buf_done(&b);
}

static double hp_dur_seconds(int64_t d) { return (double)d / 1e9; }
static int64_t hp_dur_millis(int64_t d) { return d / 1000000; }
static int64_t hp_dur_nanos(int64_t d) { return d; }

#ifdef _WIN32
/* Declared here instead of including windows.h (see std.fs above). */
__declspec(dllimport) int __stdcall QueryPerformanceCounter(long long *count);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(long long *frequency);
__declspec(dllimport) void __stdcall Sleep(unsigned long milliseconds);
__declspec(dllimport) void __stdcall GetSystemTimeAsFileTime(unsigned long long *time);

static int64_t hp_time_clock(void) {
    long long count, freq;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&freq);
    return (int64_t)(count / freq * 1000000000 + count % freq * 1000000000 / freq);
}

/* Whole milliseconds, rounded up, so a sleep is never shorter than asked. */
static void hp_time_sleep(int64_t d) {
    if (d <= 0) return;
    fflush(stdout);
    int64_t ms = d / 1000000 + (d % 1000000 != 0);
    while (ms > 0) {
        unsigned long step = ms > 86400000 ? 86400000 : (unsigned long)ms;
        Sleep(step);
        ms -= step;
    }
}

static int64_t hp_time_unix(void) { return (int64_t)time(NULL); }

static int64_t hp_time_unix_ms(void) {
    unsigned long long t; /* 100 ns ticks since 1601-01-01 */
    GetSystemTimeAsFileTime(&t);
    return (int64_t)((t - 116444736000000000ULL) / 10000);
}
#else
/* Monotonic: only differences between two readings mean something. */
static int64_t hp_time_clock(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static void hp_time_sleep(int64_t d) {
    if (d <= 0) return;
    fflush(stdout);
    struct timespec t = {(time_t)(d / 1000000000), (long)(d % 1000000000)};
    while (nanosleep(&t, &t) != 0 && errno == EINTR) {
    }
}

static int64_t hp_time_unix(void) { return (int64_t)time(NULL); }

static int64_t hp_time_unix_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_REALTIME, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
#endif

/* Called first by `main`. On Windows: no \r added to output, and UTF-8 in the console. */
#ifdef _WIN32
__declspec(dllimport) int __stdcall SetConsoleOutputCP(unsigned int code_page);
#endif
static void hp_init(void) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
    _setmode(_fileno(stderr), _O_BINARY);
    _setmode(_fileno(stdin), _O_BINARY);
    SetConsoleOutputCP(65001);
#endif
}
