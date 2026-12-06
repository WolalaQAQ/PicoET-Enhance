#pragma once
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <set>
#include <sstream>
#include <string>

namespace picoet_runtime {

constexpr uint32_t kMinHz = 1;
constexpr uint32_t kMaxHz = 90;
constexpr uint32_t kDefaultEyeHz = 90;
constexpr uint32_t kDefaultMouthHz = 90;
constexpr uint32_t kDefaultNpuProfile = 8; // SNPE LOW_BALANCED
constexpr uint32_t kStockNpuProfile = 6;   // SNPE LOW_POWER_SAVER
constexpr bool kDefaultPupilGate = true;
constexpr bool kDefaultIndependentEyes = true;
constexpr bool kDefaultEyeTracking = true;
constexpr bool kDefaultMouthTracking = true;
constexpr size_t kMaxSettingsBytes = 4096;
constexpr size_t kMaxSmallFileBytes = 64;

// Verified against PICO OS 5.13.7 /system/lib64/libSNPE.so (SNPE 1.61.0.3616)
// PerformanceProfile_t switch table at 0x1092f4 / 0x4cff08.
struct NpuProfileInfo {
    uint32_t code;
    const char* name;
};

inline constexpr NpuProfileInfo kNpuProfiles[] = {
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

inline bool valid_npu_profile(uint32_t code) {
    return code <= 8;
}

inline const char* npu_profile_name(uint32_t code) {
    for (const auto& info : kNpuProfiles) {
        if (info.code == code) return info.name;
    }
    return "unknown";
}

inline std::string trim_whitespace(const std::string& input) {
    size_t start = 0;
    while (start < input.size() &&
           (input[start] == ' ' || input[start] == '\t' || input[start] == '\r' || input[start] == '\n')) {
        ++start;
    }
    size_t end = input.size();
    while (end > start &&
           (input[end - 1] == ' ' || input[end - 1] == '\t' || input[end - 1] == '\r' || input[end - 1] == '\n')) {
        --end;
    }
    return input.substr(start, end - start);
}

inline bool parse_npu_profile(const std::string& text, uint32_t& out) {
    if (text.find('\0') != std::string::npos) return false;
    const std::string trimmed = trim_whitespace(text);
    if (trimmed.empty()) return false;
    if (trimmed.size() == 1 && trimmed[0] >= '0' && trimmed[0] <= '8') {
        out = static_cast<uint32_t>(trimmed[0] - '0');
        return true;
    }
    for (const auto& info : kNpuProfiles) {
        if (trimmed == info.name) {
            out = info.code;
            return true;
        }
    }
    return false;
}

inline bool parse_bool_token(const std::string& text, bool& out) {
    if (text.find('\0') != std::string::npos) return false;
    const std::string trimmed = trim_whitespace(text);
    if (trimmed == "1" || trimmed == "on") {
        out = true;
        return true;
    }
    if (trimmed == "0" || trimmed == "off") {
        out = false;
        return true;
    }
    return false;
}

// Shared raw-file parsers used identically by both the hook payload and picoet-config.
inline bool parse_frequency_file(const std::string& content, uint32_t& out) {
    if (content.empty() || content.size() > kMaxSmallFileBytes ||
        content.find('\0') != std::string::npos) {
        return false;
    }
    if (content[0] < '0' || content[0] > '9') return false;
    size_t pos = 0;
    unsigned long value = 0;
    while (pos < content.size() && content[pos] >= '0' && content[pos] <= '9') {
        const unsigned digit = static_cast<unsigned>(content[pos] - '0');
        if (value > (UINT32_MAX - digit) / 10) return false;
        value = value * 10 + digit;
        ++pos;
    }
    if (value == 0) return false;
    while (pos < content.size() &&
           (content[pos] == ' ' || content[pos] == '\t' || content[pos] == '\r' || content[pos] == '\n')) {
        ++pos;
    }
    if (pos != content.size()) return false;
    out = value > kMaxHz ? kMaxHz : static_cast<uint32_t>(value);
    return true;
}

inline bool parse_npu_profile_file(const std::string& content, uint32_t& out) {
    if (content.empty() || content.size() > kMaxSmallFileBytes) return false;
    return parse_npu_profile(content, out);
}

inline bool parse_bool_file(const std::string& content, bool& out) {
    if (content.empty() || content.size() > kMaxSmallFileBytes) return false;
    return parse_bool_token(content, out);
}

inline bool parse_strict_hz(const std::string& text, uint32_t& out) {
    const std::string trimmed = trim_whitespace(text);
    if (trimmed.empty() || trimmed.size() > 3) return false;
    uint32_t value = 0;
    for (char c : trimmed) {
        if (c < '0' || c > '9') return false;
        value = value * 10 + static_cast<uint32_t>(c - '0');
    }
    if (value < kMinHz || value > kMaxHz) return false;
    out = value;
    return true;
}

struct Settings {
    std::string mode = "dual";
    bool pupil_gate = kDefaultPupilGate;
    bool independent_eyes = kDefaultIndependentEyes;
    bool eye_tracking = kDefaultEyeTracking;
    bool mouth_tracking = kDefaultMouthTracking;
    uint32_t eye_hz = kDefaultEyeHz;
    uint32_t mouth_hz = kDefaultMouthHz;
    uint32_t npu_profile = kDefaultNpuProfile;
};

inline std::string format_settings(const Settings& s) {
    std::ostringstream out;
    out << "version=1\n"
        << "mode=" << s.mode << "\n"
        << "pupil_gate=" << (s.pupil_gate ? 1 : 0) << "\n"
        << "independent_eyes=" << (s.independent_eyes ? 1 : 0) << "\n"
        << "eye_tracking=" << (s.eye_tracking ? 1 : 0) << "\n"
        << "mouth_tracking=" << (s.mouth_tracking ? 1 : 0) << "\n"
        << "eye_hz=" << s.eye_hz << "\n"
        << "mouth_hz=" << s.mouth_hz << "\n"
        << "npu_profile=" << npu_profile_name(s.npu_profile) << "\n";
    return out.str();
}

inline bool parse_settings(const std::string& text, Settings& out, std::string& error) {
    if (text.size() > kMaxSettingsBytes) {
        error = "module configuration exceeds 4 KiB";
        return false;
    }
    if (text.find('\0') != std::string::npos) {
        error = "module configuration contains NUL byte";
        return false;
    }
    Settings parsed;
    std::set<std::string> seen;
    std::istringstream stream(text);
    std::string line;
    size_t line_no = 0;
    while (std::getline(stream, line)) {
        ++line_no;
        if (!line.empty() && line.back() == '\r') line.pop_back();
        const std::string trimmed = trim_whitespace(line);
        if (trimmed.empty() || trimmed[0] == '#') continue;
        const auto eq = trimmed.find('=');
        if (eq == std::string::npos || eq == 0) {
            error = "invalid line " + std::to_string(line_no);
            return false;
        }
        const std::string key = trim_whitespace(trimmed.substr(0, eq));
        const std::string value = trim_whitespace(trimmed.substr(eq + 1));
        if (!seen.insert(key).second) {
            error = "duplicate key: " + key;
            return false;
        }
        if (key == "version") {
            if (value != "1") {
                error = "unsupported module configuration version";
                return false;
            }
        } else if (key == "mode") {
            if (value != "dual" && value != "off") {
                error = "mode must be dual or off";
                return false;
            }
            parsed.mode = value;
        } else if (key == "pupil_gate") {
            if (!parse_bool_token(value, parsed.pupil_gate)) {
                error = "pupil_gate must be 0 or 1";
                return false;
            }
        } else if (key == "independent_eyes") {
            if (!parse_bool_token(value, parsed.independent_eyes)) {
                error = "independent_eyes must be 0 or 1";
                return false;
            }
        } else if (key == "eye_tracking") {
            if (!parse_bool_token(value, parsed.eye_tracking)) {
                error = "eye_tracking must be 0 or 1";
                return false;
            }
        } else if (key == "mouth_tracking") {
            if (!parse_bool_token(value, parsed.mouth_tracking)) {
                error = "mouth_tracking must be 0 or 1";
                return false;
            }
        } else if (key == "eye_hz") {
            if (!parse_strict_hz(value, parsed.eye_hz)) {
                error = "eye_hz must be an integer between 1 and 90";
                return false;
            }
        } else if (key == "mouth_hz") {
            if (!parse_strict_hz(value, parsed.mouth_hz)) {
                error = "mouth_hz must be an integer between 1 and 90";
                return false;
            }
        } else if (key == "npu_profile") {
            if (!parse_npu_profile(value, parsed.npu_profile)) {
                error = "invalid npu_profile";
                return false;
            }
        } else {
            error = "unknown key: " + key;
            return false;
        }
    }
    for (const char* required : {"version", "mode", "pupil_gate", "independent_eyes", "eye_tracking", "mouth_tracking", "eye_hz", "mouth_hz", "npu_profile"}) {
        if (seen.find(required) == seen.end()) {
            error = std::string("missing required key: ") + required;
            return false;
        }
    }
    if (!valid_npu_profile(parsed.npu_profile)) {
        error = "invalid npu_profile";
        return false;
    }
    out = parsed;
    error.clear();
    return true;
}

} // namespace picoet_runtime
