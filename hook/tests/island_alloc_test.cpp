#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

#include "sh_trampo_maps.h"

namespace {

int g_failures = 0;

void expect(bool cond, const char* msg) {
    if (!cond) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        ++g_failures;
    }
}

sh_trampo_maps_scanner_t scan_chunks(uintptr_t low, uintptr_t high, size_t page_size,
                                     const std::string& maps, size_t chunk_size) {
    sh_trampo_maps_scanner_t s;
    const bool ok = sh_trampo_maps_scanner_init(&s, low, high, page_size);
    expect(ok, "scanner_init should succeed");
    for (size_t off = 0; off < maps.size(); off += chunk_size) {
        const size_t n = (maps.size() - off < chunk_size) ? (maps.size() - off) : chunk_size;
        if (!sh_trampo_maps_scanner_feed(&s, maps.data() + off, n)) break;
    }
    sh_trampo_maps_scanner_finish(&s);
    return s;
}

void test_midpoint_proximity_and_chunking() {
    // Mimic arm64 +/- 128 MiB window around a plugin mapped near midpoint.
    constexpr size_t kPage = 4096;
    constexpr uintptr_t kPluginBase = 0x7008000000ULL;
    constexpr uintptr_t kLow = kPluginBase - 0x08000000ULL;
    constexpr uintptr_t kHigh = kPluginBase + 0x07FFFFFCULL;

    const std::string maps =
        "00400000-00500000 r-xp 00000000 00:00 0 /system/bin/pxreyetrackingservice\n"
        // Occupy exact range_low so upstream's single-hint mmap would miss.
        "6fff000000-7000100000 r-xp 00000000 00:00 0 /system/lib64/liboccupy_low.so\n"
        // Narrow sub-page gap must be ignored.
        "7000100000-7000101000 rw-p 00000000 00:00 0 [anon:adjacent]\n"
        // Plugin mapping spanning midpoint.
        "7007f00000-7008300000 r-xp 00000000 00:00 0 /system/lib64/libpxreyetracking.phoenix.so\n"
        // Another mapping above plugin.
        "7009000000-7012000000 r-xp 00000000 00:00 0 /system/lib64/libabove.so\n";

    // Feed with 1-byte, 7-byte, and 4096-byte chunks; all must yield identical candidates.
    const auto s1 = scan_chunks(kLow, kHigh, kPage, maps, 1);
    const auto s7 = scan_chunks(kLow, kHigh, kPage, maps, 7);
    const auto s4k = scan_chunks(kLow, kHigh, kPage, maps, 4096);

    expect(s1.saw_any_mapping && s1.candidates.count >= 4, "expected candidates across both gaps");
    expect(s1.candidates.count == s7.candidates.count && s1.candidates.count == s4k.candidates.count,
           "chunking must produce identical candidate count");
    for (size_t i = 0; i < s1.candidates.count; ++i) {
        expect(s1.candidates.addrs[i] == s7.candidates.addrs[i] &&
                   s1.candidates.addrs[i] == s4k.candidates.addrs[i],
               "chunking must produce identical candidate order");
        const uintptr_t addr = s1.candidates.addrs[i];
        expect((addr & (kPage - 1)) == 0, "candidate must be page aligned");
        expect(addr >= kLow && addr + kPage - 1 <= kHigh, "candidate page must lie inside [low, high]");
    }
    // Gap below plugin ends at 0x7007f00000 -> closest page to mid (~0x7008000000) is 0x7007eff000.
    expect(s1.candidates.addrs[0] == 0x7007eff000ULL, "closest candidate should sit just below plugin");
    expect(s1.candidates.addrs[1] == 0x7007efe000ULL, "backup candidate in primary gap should be adjacent");
    // Gap above plugin starts at 0x7008300000 -> distance ~0x300000 > ~0x100000 below.
    expect(s1.candidates.addrs[2] == 0x7008300000ULL, "third candidate should sit just above plugin");
}

void test_full_coverage_yields_no_candidates() {
    constexpr size_t kPage = 4096;
    const std::string maps =
        "7000000000-7010000000 r-xp 00000000 00:00 0 /system/lib64/libhuge.so\n";
    const auto s = scan_chunks(0x7001000000ULL, 0x7002000000ULL, kPage, maps, 64);
    expect(s.saw_any_mapping, "saw mapping");
    expect(s.done, "scanner should stop early once mapping passes max_end");
    expect(s.candidates.count == 0, "fully covered range must return zero candidates");
}

void test_trailing_gap_and_long_pathname() {
    constexpr size_t kPage = 4096;
    std::string long_path(6000, 'a');
    const std::string maps =
        "00100000-00200000 r-xp 00000000 00:00 0 /" + long_path + "\n"
        "7000000000-7000010000 r-xp 00000000 00:00 0 /system/lib64/libshort.so";  // no trailing LF
    const auto s = scan_chunks(0x7000000000ULL, 0x7000100000ULL, kPage, maps, 31);
    expect(s.saw_any_mapping, "saw mappings even with very long line and missing final LF");
    expect(s.candidates.count >= 1, "trailing gap after last mapping must be discovered");
    expect(s.candidates.addrs[0] >= 0x7000010000ULL && s.candidates.addrs[0] + kPage <= 0x7000101000ULL,
           "trailing gap candidate must lie after last mapping and inside bounds");
}

void test_low_floor_and_upper_overflow_guards() {
    constexpr size_t kPage = 4096;
    // range_low = 0 must clamp to SH_TRAMPO_MAPS_MIN_ADDR (0x10000).
    const std::string maps = "00001000-00002000 r--p 00000000 00:00 0 [low]\n";
    const auto s = scan_chunks(0, 0x00030000ULL, kPage, maps, 64);
    expect(s.candidates.count >= 1, "low range should still find candidates above min floor");
    for (size_t i = 0; i < s.candidates.count; ++i) {
        expect(s.candidates.addrs[i] >= SH_TRAMPO_MAPS_MIN_ADDR, "never suggest address below 0x10000");
    }

    // range_high = UINTPTR_MAX must not overflow.
    uintptr_t min_p = 0, max_e = 0;
    const bool ok = sh_trampo_maps_page_bounds(UINTPTR_MAX - 0x40000ULL, UINTPTR_MAX, kPage, &min_p, &max_e);
    expect(ok && min_p < max_e && (max_e & (kPage - 1)) == 0, "UINTPTR_MAX upper bound must not overflow");

    // Empty /proc/self/maps must not invent fake candidates.
    sh_trampo_maps_scanner_t empty_scan;
    expect(sh_trampo_maps_scanner_init(&empty_scan, 0x100000ULL, 0x200000ULL, kPage), "init empty");
    sh_trampo_maps_scanner_finish(&empty_scan);
    expect(!empty_scan.saw_any_mapping && empty_scan.candidates.count == 0,
           "empty maps input must produce zero candidates");

    // Invalid bounds must fail cleanly.
    expect(!sh_trampo_maps_page_bounds(0x200000ULL, 0x100000ULL, kPage, &min_p, &max_e), "inverted bounds rejected");
    expect(!sh_trampo_maps_page_bounds(0x100000ULL, 0x100500ULL, kPage, &min_p, &max_e), "sub-page range rejected");
    expect(!sh_trampo_maps_page_bounds(0x100000ULL, 0x200000ULL, 3000, &min_p, &max_e), "non-power-of-2 page rejected");
}

void test_malformed_lines_do_not_corrupt_scan() {
    constexpr size_t kPage = 4096;
    const std::string maps =
        "not-a-valid-line\n"
        "ffffffffffffffffffffffffffff-ffffffffffffffffffffffffffff r--p 0 0 0 [overflow]\n"
        "7000000000-7000002000 r-xp 0 0 0 [ok]\n"
        "7000008000-700000a000 r-xp 0 0 0 [ok2]\n";
    const auto s = scan_chunks(0x7000000000ULL, 0x700000a000ULL, kPage, maps, 13);
    expect(s.saw_any_mapping && s.candidates.count >= 1, "valid lines after malformed lines must still parse");
    expect(s.candidates.addrs[0] >= 0x7000002000ULL && s.candidates.addrs[0] + kPage <= 0x7000008000ULL,
           "gap between valid mappings must be selected");
}

}  // namespace

int main() {
    test_midpoint_proximity_and_chunking();
    test_full_coverage_yields_no_candidates();
    test_trailing_gap_and_long_pathname();
    test_low_floor_and_upper_overflow_guards();
    test_malformed_lines_do_not_corrupt_scan();
    if (g_failures != 0) {
        std::fprintf(stderr, "island_alloc_test: %d failure(s)\n", g_failures);
        return 1;
    }
    std::printf("PASS: island_alloc_test\n");
    return 0;
}
