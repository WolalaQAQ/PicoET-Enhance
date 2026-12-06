#pragma once

#include "high_rate.h"

#include <cstdint>
#include <cstring>

namespace expression_high_rate {

constexpr uint64_t kSlowPeriodNs = 41666667ULL;

inline uint64_t period_ns(uint32_t hz) {
    return hz == 24 ? kSlowPeriodNs : (1000000000ULL + hz - 1) / hz;
}

// Consume only the latest due slot: a source gap never creates catch-up work.
inline uint64_t consume_slot(uint64_t stamp, uint64_t period, uint64_t& next) {
    const uint64_t slot = next ? next + ((stamp - next) / period) * period : stamp;
    next = slot + period;
    return slot;
}

template <class T>
inline T read_field(const void* object, size_t offset) {
    T result;
    std::memcpy(&result, static_cast<const unsigned char*>(object) + offset, sizeof(result));
    return result;
}

// Check OpenCV cv::Mat pixel presence (+0x04 dims, +0x08 rows, +0x0c cols, +0x10 data).
// Stock camera inputs are externally borrowed cv::Mat headers whose UMatData control block
// (+0x38) is null until resized; +0x38 must only gate async ownership transfer after resize.
inline bool mat_has_pixels(const Mat* m) {
    if (!m) return false;
    const int dims = read_field<int>(m, 4);
    const int rows = read_field<int>(m, 8);
    const int cols = read_field<int>(m, 0xc);
    const void* data = read_field<const void*>(m, 0x10);
    return dims >= 2 && rows > 0 && cols > 0 && data != nullptr;
}

struct DispatchClockState {
    uint64_t next_eye = 0;
    uint64_t next_slow = 0;
    uint64_t mouth_source = 0;
    uint64_t eye_sources[2] {};
    bool has_eye_sources = false;
    bool has_mouth_source = false;
    bool blocked = false;
};

struct DispatchPlan {
    bool eye_run = false;
    bool mouth_run = false;
    bool both_run = false;
    bool skipped = false;
};

inline DispatchPlan plan_dispatch(const RateConfig& rates, DispatchClockState& state,
                                  const Mat* eye0, const Mat* eye1, const Mat* mouth,
                                  const uint64_t sources[3]) {
    DispatchPlan plan {};
    const uint64_t eye_phase = sources[0] > sources[1] ? sources[0] : sources[1];
    const bool eye_inputs_ok = mat_has_pixels(eye0) && mat_has_pixels(eye1);
    const bool eyes_fresh = eye_inputs_ok && (!state.has_eye_sources ||
        (sources[0] > state.eye_sources[0] || sources[1] > state.eye_sources[1]));
    const bool eye_due = rates.eye_hz == 90 || !state.next_eye || eye_phase >= state.next_eye;
    plan.eye_run = !state.blocked && rates.eye_enabled && eyes_fresh && eye_due;
    if (plan.eye_run && rates.eye_hz != 90)
        consume_slot(eye_phase, period_ns(rates.eye_hz), state.next_eye);

    const bool mouth_inputs_ok = mat_has_pixels(mouth);
    const bool mouth_fresh = mouth_inputs_ok && sources[2] != 0 &&
        (!state.has_mouth_source || sources[2] > state.mouth_source);
    const bool mouth_due = rates.mouth_hz == 90 || !state.next_slow || sources[2] >= state.next_slow;
    plan.mouth_run = !state.blocked && rates.mouth_enabled && mouth_fresh && mouth_due;
    if (plan.mouth_run && rates.mouth_hz != 90)
        consume_slot(sources[2], period_ns(rates.mouth_hz), state.next_slow);

    plan.both_run = plan.eye_run && plan.mouth_run;
    plan.skipped = !state.blocked && !plan.eye_run && !plan.mouth_run;
    return plan;
}

} // namespace expression_high_rate
