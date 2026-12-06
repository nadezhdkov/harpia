/* whope runtime, roadmap phase 2.
 *
 * Pasted at the top of every generated C file, so a program is one
 * translation unit with no library to link besides libc and libm.
 *
 * Strings are immutable (pointer, length) pairs. Phase 2 has no memory
 * management yet: strings built at run time are never freed. ARC arrives
 * in roadmap phase 5.
 */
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
} wh_str;

#define WH_STR(text) ((wh_str){(text), sizeof(text) - 1})

/* ---- Errors ---------------------------------------------------------- */

static void wh_panic(const char *message) {
    fflush(stdout);
    fprintf(stderr, "panic: %s\n", message);
    exit(101);
}

static void *wh_alloc(size_t size) {
    void *memory = malloc(size ? size : 1);
    if (!memory) wh_panic("out of memory");
    return memory;
}

/* ---- Lists ----------------------------------------------------------------
 * One C type for every `[]T`: the length, the room, and the elements. The
 * element size is passed where it matters. A list has value semantics: the
 * compiler copies it (wh_clone_*) whenever a variable is read as a value, so
 * two variables never share elements. Growing a list never frees the old
 * buffer (there is no memory management until ARC, roadmap phase 5c). */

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
    return (wh_list){n, n, wh_alloc((size_t)n * size)};
}

static wh_list wh_list_copy(wh_list l, size_t size) {
    wh_list r = wh_list_new(l.len, size);
    if (l.len) memcpy(r.data, l.data, (size_t)l.len * size);
    return r;
}

static void wh_list_reserve(wh_list *l, size_t size) {
    if (l->len < l->cap) return;
    if (l->cap > INT64_MAX / 2 / (int64_t)size) wh_panic("list too large");
    int64_t cap = l->cap ? l->cap * 2 : 4;
    void *data = wh_alloc((size_t)cap * size);
    if (l->len) memcpy(data, l->data, (size_t)l->len * size);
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
    char *ptr = wh_alloc((size_t)(a.len + b.len));
    memcpy(ptr, a.ptr, (size_t)a.len);
    memcpy(ptr + a.len, b.ptr, (size_t)b.len);
    return (wh_str){ptr, a.len + b.len};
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

static wh_str wh_copy(const char *text, size_t len) {
    char *ptr = wh_alloc(len);
    memcpy(ptr, text, len);
    return (wh_str){ptr, (int64_t)len};
}

static wh_str wh_int_str(int64_t value) {
    char buffer[32];
    int len = snprintf(buffer, sizeof buffer, "%" PRId64, value);
    return wh_copy(buffer, (size_t)len);
}

/* The shortest text that reads back as the same float, written like Python
 * does: fixed notation for exponents from -4 to 15 (0.1, 100.0), scientific
 * otherwise (1e+21, 1.5e-07). There is always a `.` or an exponent, so a
 * float never looks like an int. */
static wh_str wh_float_str(double value) {
    if (isnan(value)) return WH_STR("nan");
    if (isinf(value)) return value > 0 ? WH_STR("inf") : WH_STR("-inf");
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
    return wh_copy(buffer, (size_t)len);
}

static wh_str wh_bool_str(bool value) {
    return value ? WH_STR("true") : WH_STR("false");
}

/* ---- Input and output ----------------------------------------------------- */

static void wh_write(wh_str text) {
    fwrite(text.ptr, 1, (size_t)text.len, stdout);
}

/* One line from standard input, without its line break; "" at end of input. */
static wh_str wh_input(wh_str prompt) {
    wh_write(prompt);
    fflush(stdout);
    size_t capacity = 64, len = 0;
    char *ptr = wh_alloc(capacity);
    int c;
    while ((c = getchar()) != EOF && c != '\n') {
        if (len == capacity) {
            capacity *= 2;
            ptr = realloc(ptr, capacity);
            if (!ptr) wh_panic("out of memory");
        }
        ptr[len++] = (char)c;
    }
    if (len > 0 && ptr[len - 1] == '\r') len--;
    return (wh_str){ptr, (int64_t)len};
}
