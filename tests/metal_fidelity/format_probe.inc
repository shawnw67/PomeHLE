// Compare the return count and bytes written, including embedded NULs.
static void probe_format(void) {
    int (*volatile format)(char *, size_t, const char *, ...) = snprintf;
#define FORMAT_CASE(name, cap, fmt, ...) do { \
    char dst[97]; \
    memset(dst, 0xa5, sizeof dst); \
    int n = format(dst, cap, fmt, __VA_ARGS__); \
    size_t used = cap ? MIN((size_t)n + 1, (size_t)cap) : 0; \
    printf("TRACE_IOS family=abi case=" #name " value=%d,", n); \
    for (size_t i = 0; i <= used; ++i) printf("%02x", (unsigned char)dst[i]); \
    putchar('\n'); \
} while (0)
    FORMAT_CASE(decimal, 96, "%d:%u", -7, 42u);
    FORMAT_CASE(signed, 96, "%+06d/% 5d", 42, 3);
    FORMAT_CASE(dynamic, 96, "%*.*d:%d", -8, 4, -7, 19);
    FORMAT_CASE(narrow, 96, "%hhd/%hu/%hhu", 0x181, 0x12345, 511);
    FORMAT_CASE(hex, 96, "%#010x/%#.5o", 0x1au, 42u);
    FORMAT_CASE(wide, 96, "%016llX/%+ld", 0x123456789ABCULL, 7L);
    FORMAT_CASE(zero, 96, "%.0d|%#.0o|%.0x", 0, 0u, 0u);
    FORMAT_CASE(percent, 96, "%d%% %s", 89, "hello");
    FORMAT_CASE(string, 96, "%*.*s/%s", 8, 3, "hello", "hello");
    FORMAT_CASE(character, 96, "%c/%c", 0xe9, 65);
    FORMAT_CASE(embedded, 96, "%c-%d", 0, 34);
    FORMAT_CASE(float, 96, "%+08.2f|%.*f", -1.25, 4, 0.125);
    FORMAT_CASE(scientific, 96, "%.3e|%.1E", 125.0, 0.125);
    FORMAT_CASE(general, 96, "%.3g/%G", 12345.0, 1.e-6);
    FORMAT_CASE(mixed, 96, "%ld:%s:%g:%zu:%d:%d:%d:%d:%d:%d", -7L, "hello", 0.5, (size_t)1025, 1, 2, 3, 4, 5, 6);
    FORMAT_CASE(trunc, 5, "%08d", 17);
    FORMAT_CASE(measure, 0, "%-7.4s/%09.2f", "hello", 5.5);
    FORMAT_CASE(negprec, 96, "%.*s %.*d", -1, "hello", -2, 31);
    FORMAT_CASE(round, 96, "%.0f %.0f %.0f", 2.5, 3.5, -0.0);
    FORMAT_CASE(hexfloat, 96, "%.2a", 0.125);
    FORMAT_CASE(pos_pair, 96, "%2$d/%1$d", 11, -7);
    FORMAT_CASE(pos_repeat, 96, "%1$d %1$04d %1$d", 42);
    FORMAT_CASE(pos_mixed, 96, "%2$s:%1$+06d/%2$s", -8, "hello");
    FORMAT_CASE(pos_fp, 96, "%2$.2f|%1$ld|%2$e", 19L, 1.25);
    FORMAT_CASE(pos_width, 96, "%2$*1$d:%1$d", -6, 31);
    FORMAT_CASE(pos_precision, 96, "%2$.*1$s", 3, "hello");
    FORMAT_CASE(pos_both, 96, "%3$*2$.*1$f", 3, 9, 1.25);
    FORMAT_CASE(pos_trunc, 4, "%1$08d%1$08d", 7);
    FORMAT_CASE(pos_size, 0, "%1$s%1$s%1$s", "hello");
    FORMAT_CASE(pos_tail, 96, "%10$d%9$d%8$d%7$d%6$d%5$d%4$d%3$d%2$d%1$d", 1,2,3,4,5,6,7,8,9,10);
    FORMAT_CASE(pos_narrow, 96, "%2$hhd %1$hhu", 511, 129);
    FORMAT_CASE(size_one, 1, "%15.2f", 123.5);
    FORMAT_CASE(intmin, 96, "%lld|%llu|%hhd", LLONG_MIN, ULLONG_MAX, -128);
    FORMAT_CASE(null_ptr, 96, "%p", (void *)0);
    FORMAT_CASE(signzero, 96, "%+f/%#.0f/%#.3g", -0., 1., 3.);
    FORMAT_CASE(trim, 96, "%.0s/%.0u/%#.0o", "hello", 0u, 0u);
    FORMAT_CASE(unicode, 96, "%.2s:%.4s", "猫!", "猫!");
    FORMAT_CASE(smallbuf, 6, "<%10s>%d", "hello", 7);
#undef FORMAT_CASE
    const unichar wide_text[] = {0x732b, 0x6c34, 0xd83d, 0xdc08, 0x21, 0};
#define NS_CASE(name, fmt, ...) do { \
    NSString *result = [NSString stringWithFormat:@fmt, __VA_ARGS__]; \
    NSData *raw = [result dataUsingEncoding:NSUTF8StringEncoding]; \
    printf("TRACE_IOS family=abi case=ns_" #name " value=%lu,", (unsigned long)raw.length); \
    for (NSUInteger i=0; i<raw.length; ++i) printf("%02x", ((const unsigned char *)raw.bytes)[i]); \
    putchar('\n'); \
} while (0)
    NS_CASE(objects, "%2$@/%1$@/%2$@", @"猫", @"水");
    NS_CASE(number, "%1$ld / %1$ld", 51L);
    NS_CASE(mix, "%2$@%1$04d", 23, @"猫");
    NS_CASE(integer, "%2$+05d %1$d", 5, -9);
    NS_CASE(percent, "%% %@ %%", @"猫");
    NS_CASE(char, "%C-%C", (unichar)0x732b, (unichar)0x6c34);
    NS_CASE(wide, "%S", wide_text);
    NS_CASE(wide_tail, "%S", wide_text + 2);
    NS_CASE(wide_pad, "%7S", wide_text);
    NS_CASE(wide_left, "%-7S!", wide_text);
    NS_CASE(wide_empty, "[%S]", wide_text + 5);
    NS_CASE(wide_pos, "%2$S/%1$C", (unichar)0x6c34, wide_text);
    NS_CASE(pad, "%3@", @"猫");
    NS_CASE(pad_pair, "%5@", @"🐈");
    NS_CASE(dynam, "%*.*d|%d", -8, 4, -7, 19);
    NS_CASE(f64, "%.2f %@", 1.25, @"猫");
    NS_CASE(legacy_combo, "%*.*d|%3@", -8, 4, -7, @"猫");
    NS_CASE(pad_c, "[%4C]", (unichar)0x732b);
    NS_CASE(pair_chars, "%C%C", (unichar)0xd83d, (unichar)0xdc08);
    NS_CASE(pair_chars_pos, "[%2$C%1$C]", (unichar)0xdc08, (unichar)0xd83d);
#undef NS_CASE
}
