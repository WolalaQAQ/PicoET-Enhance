#include "../src/runtime_settings.h"
#include <cstdio>
#include <cstdlib>
#include <string>

using namespace picoet_runtime;

static unsigned checks = 0;
static void check(bool condition, const char* label) {
    ++checks;
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", label);
        std::exit(1);
    }
}

int main() {
    check(kDefaultNpuProfile == 8 && std::string(npu_profile_name(kDefaultNpuProfile)) == "low_balanced", "default profile is low_balanced");
    // 1. Verify all 9 SNPE 1.61.0.3616 PerformanceProfile_t entries by code and name.
    const struct { uint32_t code; const char* name; } expected[] = {
        {0, "balanced"},
        {1, "high_performance"},
        {2, "power_saver"},
        {3, "system_settings"},
        {4, "sustained_high_performance"},
        {5, "burst"},
        {6, "low_power_saver"},
        {7, "high_power_saver"},
        {8, "low_balanced"},
    };
    for (const auto& item : expected) {
        check(valid_npu_profile(item.code), "valid code");
        check(std::string(npu_profile_name(item.code)) == item.name, "name matches code");
        uint32_t parsed = 99;
        check(parse_npu_profile(std::to_string(item.code) + "\n", parsed) && parsed == item.code, "parse numeric");
        parsed = 99;
        check(parse_npu_profile(std::string("  ") + item.name + "\r\n", parsed) && parsed == item.code, "parse name");
        parsed = 99;
        check(parse_npu_profile_file(std::string(item.name) + "\n", parsed) && parsed == item.code, "parse profile file");
    }
    check(!valid_npu_profile(9), "reject code 9");
    check(std::string(npu_profile_name(9)) == "unknown", "unknown name for 9");
    uint32_t bad = 0;
    for (const char* invalid : {"", "9", "-1", "00", "turbo", "BALANCED", "6 extra"}) {
        check(!parse_npu_profile(invalid, bad), "reject invalid profile");
        check(!parse_npu_profile_file(invalid, bad), "reject invalid profile file");
    }
    check(!parse_npu_profile_file(std::string("balanced\0", 9), bad), "reject NUL in profile file");
    check(!parse_npu_profile_file(std::string(60, ' ') + "balanced", bad), "reject >64B padded profile file");

    // 2. Shared raw frequency and bool file parsers (identical across hook and picoet-config).
    uint32_t hz = 0;
    check(parse_frequency_file("60\n", hz) && hz == 60, "valid hz with newline");
    check(parse_frequency_file("24 \r\n", hz) && hz == 24, "valid hz with trailing ws");
    check(parse_frequency_file("120\n", hz) && hz == 90, "clamp >90 hz to 90");
    check(!parse_frequency_file(" 45\n", hz), "reject leading space in frequency file");
    check(!parse_frequency_file("0\n", hz), "reject zero hz");
    check(!parse_frequency_file("60 extra\n", hz), "reject trailing text");
    check(!parse_frequency_file(std::string("60\0\n", 4), hz), "reject embedded NUL in hz");
    check(!parse_frequency_file("60" + std::string(64, ' '), hz), "reject >64B hz file");

    bool flag = false;
    check(parse_bool_file("1\n", flag) && flag, "parse bool 1");
    check(parse_bool_file("on\r\n", flag) && flag, "parse bool on");
    check(parse_bool_file("0\n", flag) && !flag, "parse bool 0");
    check(parse_bool_file("off\n", flag) && !flag, "parse bool off");
    check(!parse_bool_file("yes\n", flag), "reject yes");
    check(!parse_bool_file(std::string("1\0", 2), flag), "reject NUL in bool");
    check(!parse_bool_file(std::string(65, '1'), flag), "reject >64B bool");

    // 3. Parse & format roundtrip (including independent mouth_hz > eye_hz and eye/mouth toggles off).
    Settings s;
    std::string error;
    check(parse_settings("version=1\nmode=dual\npupil_gate=0\nindependent_eyes=0\neye_tracking=0\nmouth_tracking=0\neye_hz=45\nmouth_hz=60\nnpu_profile=low_balanced\n", s, error), "valid dual with features off and mouth > eye");
    check(s.mode == "dual" && !s.pupil_gate && !s.independent_eyes && !s.eye_tracking && !s.mouth_tracking && s.eye_hz == 45 && s.mouth_hz == 60 && s.npu_profile == 8, "parsed fields");
    const std::string formatted = format_settings(s);
    check(formatted == "version=1\nmode=dual\npupil_gate=0\nindependent_eyes=0\neye_tracking=0\nmouth_tracking=0\neye_hz=45\nmouth_hz=60\nnpu_profile=low_balanced\n", "formatted output");

    // 4. Accept numeric profile, on/off bool tokens, and off mode + stock low_power_saver.
    check(parse_settings("version=1\nmode=off\npupil_gate=on\nindependent_eyes=off\neye_tracking=off\nmouth_tracking=on\neye_hz=24\nmouth_hz=90\nnpu_profile=6\n", s, error), "valid off + numeric profile");
    check(s.mode == "off" && s.pupil_gate && !s.independent_eyes && !s.eye_tracking && s.mouth_tracking && s.eye_hz == 24 && s.mouth_hz == 90 && s.npu_profile == 6, "parsed off fields");
    check(format_settings(s) == "version=1\nmode=off\npupil_gate=1\nindependent_eyes=0\neye_tracking=0\nmouth_tracking=1\neye_hz=24\nmouth_hz=90\nnpu_profile=low_power_saver\n", "normalized formatting");

    // 5. Reject incomplete or invalid configurations (full draft required).
    for (const char* bad_cfg : {
            "version=1\n",                                                                                                                               // incomplete draft
            "version=1\nmode=dual\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",                                                                      // missing feature toggles
            "version=1\nmode=dual\npupil_gate=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",                      // missing independent_eyes
            "version=1\nmode=dual\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",                // missing pupil_gate
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",                  // missing eye_tracking
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",                    // missing mouth_tracking
            "version=1\nmode=dual\npupil_gate=2\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",  // invalid pupil_gate
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=yes\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",// invalid independent_eyes
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=yes\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",// invalid eye_tracking
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=yes\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",// invalid mouth_tracking
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\n",                        // missing npu_profile
            "mode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=90\nmouth_hz=90\nnpu_profile=balanced\n",             // missing version
            "version=2\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=90\nmouth_hz=90\nnpu_profile=balanced\n",  // wrong version
            "version=1\nmode=on\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=90\nmouth_hz=90\nnpu_profile=balanced\n",    // non-canonical mode
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=0\nmouth_hz=0\nnpu_profile=balanced\n",    // 0 hz
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=91\nmouth_hz=90\nnpu_profile=balanced\n",  // > 90 hz
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=90\nmouth_hz=91\nnpu_profile=balanced\n",  // mouth > 90 hz
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=9\n",         // invalid npu
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n",
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\nunknown=1\n",
            "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\nnot-a-pair\n",
         }) {
        check(!parse_settings(bad_cfg, s, error) && !error.empty(), "reject bad settings");
    }
    static constexpr char kValidNoNul[] =
        "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n";
    static constexpr char kWithEmbeddedNul[] =
        "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\nmouth_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\0\n";
    check(parse_settings(std::string(kValidNoNul, sizeof(kValidNoNul) - 1), s, error),
          "identical valid input without NUL passes");
    check(!parse_settings(std::string(kWithEmbeddedNul, sizeof(kWithEmbeddedNul) - 1), s, error),
          "reject embedded NUL in settings");

    std::printf("%u runtime settings checks passed\n", checks);
    return 0;
}
