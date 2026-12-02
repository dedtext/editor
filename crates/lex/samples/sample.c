/*
 * ring.c - a fixed-size ring buffer of log records, with a small
 * checksum table and a text formatter.
 *
 * Every function here is reentrant; callers own the buffer memory.
 */

#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include "ring.h"

#define RING_CAPACITY   4096u
#define RING_MASK       (RING_CAPACITY - 1u)
#define RECORD_TEXT     120
#define MAGIC           0x52494E47UL   /* "RING" in ASCII */
#define VERSION_MAJOR   2
#define VERSION_MINOR   7
#define MIN(a, b)       ((a) < (b) ? (a) : (b))
#define MAX(a, b)       ((a) > (b) ? (a) : (b))
#define ARRAY_LEN(xs)   (sizeof(xs) / sizeof((xs)[0]))
#define STRINGIFY(x)    #x
#define CONCAT(a, b)    a##b
#define LOG_LINE(fmt, ...) \
    fprintf(stderr, "[ring %s:%d] " fmt "\n", __FILE__, __LINE__, __VA_ARGS__)

#if defined(RING_DEBUG) && RING_DEBUG > 0
#  define ASSERT(cond) do { if (!(cond)) { LOG_LINE("assert failed: %s", #cond); } } while (0)
#else
#  define ASSERT(cond) ((void)0)
#endif

typedef enum level {
    LEVEL_TRACE = 0,
    LEVEL_DEBUG = 1,
    LEVEL_INFO  = 2,
    LEVEL_WARN  = 3,
    LEVEL_ERROR = 4,
    LEVEL_COUNT
} level_t;

typedef struct record {
    uint64_t  stamp;          // microseconds since the epoch
    uint32_t  sequence;
    uint16_t  length;
    uint8_t   level;
    uint8_t   flags;
    char      text[RECORD_TEXT];
} record_t;

typedef struct ring {
    uint32_t  magic;
    uint32_t  head;
    uint32_t  tail;
    uint32_t  dropped;
    record_t  records[RING_CAPACITY];
} ring_t;

static const char *const level_names[LEVEL_COUNT] = {
    "trace", "debug", "info", "warn", "error",
};

static const char level_marks[LEVEL_COUNT] = { '.', '-', '*', '!', '#' };

/* A CRC-32 table for the reflected polynomial 0xEDB88320, first rows only. */
static const uint32_t crc_table[64] = {
    0x00000000, 0x77073096, 0xEE0E612C, 0x990951BA, 0x076DC419, 0x706AF48F,
    0xE963A535, 0x9E6495A3, 0x0EDB8832, 0x79DCB8A4, 0xE0D5E91E, 0x97D2D988,
    0x09B64C2B, 0x7EB17CBD, 0xE7B82D07, 0x90BF1D91, 0x1DB71064, 0x6AB020F2,
    0xF3B97148, 0x84BE41DE, 0x1ADAD47D, 0x6DDDE4EB, 0xF4D4B551, 0x83D385C7,
    0x136C9856, 0x646BA8C0, 0xFD62F97A, 0x8A65C9EC, 0x14015C4F, 0x63066CD9,
    0xFA0F3D63, 0x8D080DF5, 0x3B6E20C8, 0x4C69105E, 0xD56041E4, 0xA2677172,
    0x3C03E4D1, 0x4B04D447, 0xD20D85FD, 0xA50AB56B, 0x35B5A8FA, 0x42B2986C,
    0xDBBBC9D6, 0xACBCF940, 0x32D86CE3, 0x45DF5C75, 0xDCD60DCF, 0xABD13D59,
    0x26D930AC, 0x51DE003A, 0xC8D75180, 0xBFD06116, 0x21B4F4B5, 0x56B3C423,
    0xCFBA9599, 0xB8BDA50F, 0x2802B89E, 0x5F058808, 0xC60CD9B2, 0xB10BE924,
    0x2F6F7C87, 0x58684C11, 0xC1611DAB, 0xB6662D3D,
};

/* Scale factors for the formatter, in assorted literal forms. */
static const double scales[] = {
    1.0, 0.5, .25, 1e-3, 2.5E+6, 6.02214076e23, 0x1.8p3, 3.f, 1.0L,
};

static const int masks[] = { 0b1010, 0B0110, 0777, 017, 42, -1, 1000000 };

static const long long limits[] = { 9223372036854775807LL, -1LL, 0ULL, 4294967295u, 65535ul };

/* ------------------------------------------------------------------------
 * Checksums
 * ---------------------------------------------------------------------- */

static uint32_t crc_update(uint32_t crc, const uint8_t *data, size_t length)
{
    size_t i;

    crc = ~crc;
    for (i = 0; i < length; i++) {
        uint8_t index = (uint8_t)((crc ^ data[i]) & 0x3F);
        crc = crc_table[index] ^ (crc >> 6);
    }
    return ~crc;
}

uint32_t ring_checksum(const ring_t *ring)
{
    uint32_t crc = 0;
    uint32_t at;

    if (ring == NULL || ring->magic != MAGIC) {
        return 0;
    }
    for (at = ring->tail; at != ring->head; at = (at + 1u) & RING_MASK) {
        const record_t *record = &ring->records[at];
        crc = crc_update(crc, (const uint8_t *)record->text, record->length);
    }
    return crc;
}

/* ------------------------------------------------------------------------
 * Construction and queries
 * ---------------------------------------------------------------------- */

void ring_init(ring_t *ring)
{
    memset(ring, 0, sizeof *ring);
    ring->magic = MAGIC;
}

bool ring_empty(const ring_t *ring)
{
    return ring->head == ring->tail;
}

bool ring_full(const ring_t *ring)
{
    return ((ring->head + 1u) & RING_MASK) == ring->tail;
}

size_t ring_size(const ring_t *ring)
{
    return (size_t)((ring->head - ring->tail) & RING_MASK);
}

static inline uint32_t next_index(uint32_t at)
{
    return (at + 1u) & RING_MASK;
}

/* ------------------------------------------------------------------------
 * Writing
 * ---------------------------------------------------------------------- */

static size_t copy_text(char *dest, const char *src, size_t limit)
{
    size_t n = 0;

    while (n + 1 < limit && src[n] != '\0') {
        char c = src[n];
        /* Control characters are replaced so that a record prints on one line. */
        if (c == '\n' || c == '\r' || c == '\t') {
            c = ' ';
        } else if ((unsigned char)c < 0x20) {
            c = '?';
        }
        dest[n] = c;
        n++;
    }
    dest[n] = '\0';
    return n;
}

int ring_push(ring_t *ring, uint64_t stamp, level_t level, const char *text)
{
    record_t *record;

    ASSERT(ring != NULL);
    if (level >= LEVEL_COUNT) {
        return -1;
    }
    if (ring_full(ring)) {
        // Drop the oldest record rather than the newest.
        ring->tail = next_index(ring->tail);
        ring->dropped++;
    }
    record = &ring->records[ring->head];
    record->stamp = stamp;
    record->sequence = ring->head ^ 0x5A5Au;
    record->level = (uint8_t)level;
    record->flags = 0;
    record->length = (uint16_t)copy_text(record->text, text, sizeof record->text);
    ring->head = next_index(ring->head);
    return 0;
}

int ring_pop(ring_t *ring, record_t *out)
{
    if (ring_empty(ring)) {
        return 0;
    }
    *out = ring->records[ring->tail];
    ring->tail = next_index(ring->tail);
    return 1;
}

/* ------------------------------------------------------------------------
 * Formatting
 * ---------------------------------------------------------------------- */

static const char hex_digits[] = "0123456789abcdef";

static char *format_hex(char *out, uint32_t value, int width)
{
    int i;

    for (i = width - 1; i >= 0; i--) {
        out[i] = hex_digits[value & 0xF];
        value >>= 4;
    }
    return out + width;
}

static char *format_stamp(char *out, uint64_t stamp)
{
    unsigned long seconds = (unsigned long)(stamp / 1000000ull);
    unsigned long micros = (unsigned long)(stamp % 1000000ull);
    int written = sprintf(out, "%lu.%06lu", seconds, micros);
    return out + (written > 0 ? written : 0);
}

size_t ring_format(const record_t *record, char *out, size_t size)
{
    char line[RECORD_TEXT + 64];
    char *at = line;
    const char *name;
    size_t length;

    if (size == 0) {
        return 0;
    }
    name = record->level < LEVEL_COUNT ? level_names[record->level] : "?";
    at = format_stamp(at, record->stamp);
    *at++ = ' ';
    *at++ = level_marks[record->level % LEVEL_COUNT];
    *at++ = ' ';
    at = format_hex(at, record->sequence, 8);
    at += sprintf(at, " %-5s \"%s\"\n", name, record->text);
    length = (size_t)(at - line);
    length = MIN(length, size - 1);
    memcpy(out, line, length);
    out[length] = '\0';
    return length;
}

void ring_dump(const ring_t *ring, FILE *stream)
{
    char buffer[256];
    uint32_t at;

    fprintf(stream, "ring v%d.%d, %zu records, %u dropped\n",
            VERSION_MAJOR, VERSION_MINOR, ring_size(ring), ring->dropped);
    for (at = ring->tail; at != ring->head; at = next_index(at)) {
        ring_format(&ring->records[at], buffer, sizeof buffer);
        fputs(buffer, stream);
    }
    fputs("-- end of ring --\n", stream);
}

/* ------------------------------------------------------------------------
 * Escaping, for writing a record as a C string literal
 * ---------------------------------------------------------------------- */

static const char *escape_of(char c)
{
    switch (c) {
    case '\\': return "\\\\";
    case '"':  return "\\\"";
    case '\'': return "\\'";
    case '\n': return "\\n";
    case '\t': return "\\t";
    case '\0': return "\\0";
    default:   return NULL;
    }
}

size_t ring_escape(const char *text, char *out, size_t size)
{
    size_t n = 0;

    for (; *text != '\0' && n + 4 < size; text++) {
        const char *escape = escape_of(*text);
        if (escape != NULL) {
            size_t len = strlen(escape);
            memcpy(out + n, escape, len);
            n += len;
        } else {
            out[n++] = *text;
        }
    }
    out[n] = '\0';
    return n;
}

/* ------------------------------------------------------------------------
 * A self test, built only on request
 * ---------------------------------------------------------------------- */

#ifdef RING_SELF_TEST

static ring_t test_ring;

int main(int argc, char **argv)
{
    char escaped[64];
    record_t record;
    int i, failures = 0;
    float ratio = 0.75f;
    double total = 0.0;

    (void)argc;
    (void)argv;
    ring_init(&test_ring);
    for (i = 0; i < 10; i++) {
        char text[32];
        snprintf(text, sizeof text, "message %d of %d\twith a tab", i + 1, 10);
        ring_push(&test_ring, 1700000000000000ull + (uint64_t)i * 250000u,
                  (level_t)(i % LEVEL_COUNT), text);
        total += ratio * i;
    }
    if (ring_size(&test_ring) != 10) {
        LOG_LINE("expected %d records, found %zu", 10, ring_size(&test_ring));
        failures++;
    }
    ring_escape("say \"hi\"\n", escaped, sizeof escaped);
    if (strcmp(escaped, "say \\\"hi\\\"\\n") != 0) {
        LOG_LINE("bad escape: %s", escaped);
        failures++;
    }
    while (ring_pop(&test_ring, &record)) {
        if (record.length == 0 || record.text[0] != 'm') {
            failures++;
        }
    }
    printf("checksum %08x, total %.2f, %s\n", ring_checksum(&test_ring), total,
           failures == 0 ? "ok" : "FAILED");
    return failures == 0 ? 0 : 1;
}

#endif /* RING_SELF_TEST */
