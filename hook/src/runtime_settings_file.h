#pragma once
#include "runtime_settings.h"
#include <string>

namespace picoet_runtime {

constexpr const char kModeFile[] = "/data/local/tmp/picoet-mode";
constexpr const char kGateFile[] = "/data/local/tmp/picoet-gate";
constexpr const char kIndependentEyesFile[] = "/data/local/tmp/picoet-independent-eyes";
constexpr const char kEyeTrackingFile[] = "/data/local/tmp/picoet-eye-tracking";
constexpr const char kMouthTrackingFile[] = "/data/local/tmp/picoet-mouth-tracking";
constexpr const char kEyeHzFile[] = "/data/local/tmp/picoet-eye-hz";
constexpr const char kMouthHzFile[] = "/data/local/tmp/picoet-mouth-hz";
constexpr const char kNpuProfileFile[] = "/data/local/tmp/picoet-npu-profile";

bool read_runtime_settings(Settings& out, std::string& error);
bool write_runtime_params(const Settings& settings, std::string& error);

} // namespace picoet_runtime
