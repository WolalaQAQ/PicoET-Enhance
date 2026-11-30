#include "camera_bridge.h"
#include <cstring>

namespace {
template<class T> T load(const void* p, size_t offset) {
    T value; std::memcpy(&value, static_cast<const uint8_t*>(p) + offset, sizeof(value)); return value;
}
constexpr uint32_t PREFIX_BYTES = 640000, MAX_BYTES = 2 * 1024 * 1024;
}
void CameraBridge::arm(PTJSource* owner, uint64_t owner_session, CameraSubmit function, StockSubmit labels,
                        uint64_t generation, bool audited, CameraSubmitStream streams, CameraEpoch capture,
                        CameraAdvanceEpoch advance_capture) {
    std::lock_guard<std::mutex> lock(gate);
    source = owner; session = owner_session; submit = function;
    submit_stream = streams;
    get_capture_epoch = capture; advance_capture_epoch = advance_capture; capture_epoch = 0;
    pending_reopen = false; saw_bad_length = false; pending_identity = 0; pending_sensor = 0;
    stock_submit = labels; service_generation = generation; audited_camera5 = audited;
    association.reset_context(session, service_generation);
    counts.last_identity = 0; counts.last_sensor_ns = 0; counts.first_identity = 0;
    fault = false;
    accepting.store(++epoch, std::memory_order_release);
}
void CameraBridge::on_frame(uint64_t entry_epoch, const void* listener, const void* frame) {
    ++counts.callbacks;
    if (!entry_epoch) { ++counts.disarmed; return; }
    std::unique_lock<std::mutex> lock(gate, std::try_to_lock);
    if (!lock.owns_lock()) { ++counts.gate_busy; return; }
    if (accepting.load(std::memory_order_relaxed) != entry_epoch) { ++counts.stale_epoch; return; }
    if (!listener || load<uint32_t>(listener, 16) != 5) { ++counts.other_camera; return; }
    if (!frame) { ++counts.null_header; return; }
    // One immutable vendor header from this callback. Header byte zero is not a camera ID here.
    const uint64_t sensor = load<uint64_t>(frame, 24);
    const uint64_t vendor = load<uint64_t>(frame, 32);
    const uint64_t identity = load<uint64_t>(frame, 48);
    const uint32_t bytes = load<uint32_t>(frame, 60);
    const uint8_t* pixels = load<const uint8_t*>(frame, 96);
    counts.last_byte_count = bytes;
    if (!pixels) { ++counts.null_pixels; return; }
    if (bytes < PREFIX_BYTES || bytes > MAX_BYTES) {
        if (counts.last_identity.load(std::memory_order_relaxed)) saw_bad_length = true;
        ++counts.bad_length; return;
    }
    if (load<uint32_t>(frame, 16) != 36) { ++counts.bad_format; return; }
    if (!identity) { ++counts.missing_identity; return; }
    if (!sensor) { ++counts.missing_sensor; return; }
    if (get_capture_epoch) {
        const uint64_t current = get_capture_epoch(source);
        if (!current) { ++counts.no_subscriber; return; }
        if (current != capture_epoch) {
            capture_epoch = current;
            counts.last_identity = 0;
            pending_reopen = false; saw_bad_length = false;
            pending_identity = 0; pending_sensor = 0;
            association.reset_context(session, service_generation);
        }
    }
    constexpr uint64_t REOPEN_MIN_GAP_NS = 20000000ULL;
    constexpr uint64_t MIN_FRAME_PERIOD_NS = 5000000ULL;
    const uint64_t previous = counts.last_identity.load(std::memory_order_relaxed);
    const uint64_t previous_sensor = counts.last_sensor_ns.load(std::memory_order_relaxed);
    bool restarted = false;
    if (pending_reopen) {
        const bool low_eq_reopen = previous && previous <= 4 && pending_identity == previous &&
            identity > pending_identity && identity - pending_identity <= 16 &&
            previous_sensor && sensor > previous_sensor && sensor > pending_sensor;
        if (!low_eq_reopen && previous && identity > previous &&
            (!previous_sensor || sensor > previous_sensor)) {
            // Committed stream resumed normally; discard unconfirmed candidate without letting
            // its timestamp poison the committed sensor clock.
            pending_reopen = false; pending_identity = 0; pending_sensor = 0;
        } else {
            if (previous_sensor && sensor < previous_sensor) {
                pending_reopen = false;
                if (identity < previous) ++counts.backwards;
                else ++counts.sensor_backwards;
                fault = true; accepting.store(0, std::memory_order_release); return;
            }
            if (previous_sensor && sensor == previous_sensor) {
                association.invalidate_sensor(sensor); ++counts.sensor_duplicate; return;
            }
            // Relative to the committed baseline, sensor time is strictly advancing.
            // A low reopen ID (1..4) must never fault due to an earlier unconfirmed candidate's bogus timestamp.
            if (sensor <= pending_sensor) {
                if (identity <= 4) {
                    pending_identity = identity; pending_sensor = sensor;
                    return;
                }
                pending_reopen = false; pending_identity = 0; pending_sensor = 0;
                ++counts.sensor_duplicate; return;
            }
            if (identity < pending_identity) {
                if (identity <= 4 || sensor - pending_sensor >= REOPEN_MIN_GAP_NS) {
                    pending_identity = identity; pending_sensor = sensor; return;
                }
                pending_reopen = false;
                ++counts.backwards; fault = true; accepting.store(0, std::memory_order_release); return;
            }
            if (identity == pending_identity) {
                if (identity <= 4) {
                    pending_sensor = sensor; return;
                }
                association.invalidate_identity(identity); association.invalidate_sensor(sensor);
                ++counts.duplicate; return;
            }
            const uint64_t step = identity - pending_identity;
            const bool plausible_from_start = pending_identity <= 4 ||
                (previous_sensor && pending_sensor > previous_sensor &&
                 (pending_sensor - previous_sensor) >= pending_identity * MIN_FRAME_PERIOD_NS);
            const bool plausible_step = step <= 16 && (sensor - pending_sensor) >= step * MIN_FRAME_PERIOD_NS;
            if (!plausible_from_start || !plausible_step) {
                pending_reopen = false; pending_identity = 0; pending_sensor = 0;
                if (identity == previous) {
                    association.invalidate_identity(identity); association.invalidate_sensor(sensor);
                    ++counts.duplicate;
                }
                return;
            }
            if (advance_capture_epoch) {
                const uint64_t next = advance_capture_epoch(source);
                if (!next) {
                    // Preserve pending reopen state until shared channel recovers.
                    pending_identity = identity; pending_sensor = sensor;
                    ++counts.no_subscriber; return;
                }
                capture_epoch = next;
            }
            pending_reopen = false; pending_identity = 0; pending_sensor = 0;
            association.reset_context(session, service_generation);
            counts.first_identity = identity;
            restarted = true;
        }
    } else {
        const bool sensor_advancing = previous_sensor && sensor > previous_sensor;
        const bool gap_ok = sensor_advancing &&
            (saw_bad_length || (sensor - previous_sensor) >= REOPEN_MIN_GAP_NS);
        if (identity == previous) {
            if (identity <= 4 && sensor_advancing) {
                pending_reopen = true; pending_identity = identity; pending_sensor = sensor;
                return;
            }
            association.invalidate_identity(identity); association.invalidate_sensor(sensor);
            ++counts.duplicate; return;
        }
        if (identity < previous) {
            // A fresh HAL restart begins at low IDs (1..4) and can arrive within one frame interval
            // after an old-camera frame consumed a pre-START epoch bump; quarantine and confirm on next frame.
            if (gap_ok || (sensor_advancing && identity <= 4)) {
                pending_reopen = true; pending_identity = identity; pending_sensor = sensor;
                return;
            }
            ++counts.backwards; fault = true; accepting.store(0, std::memory_order_release); return;
        }
    }
    if (!restarted && previous_sensor && sensor == previous_sensor) {
        association.invalidate_sensor(sensor); ++counts.sensor_duplicate; return;
    }
    if (!restarted && previous_sensor && sensor < previous_sensor) {
        ++counts.sensor_backwards; fault = true; accepting.store(0, std::memory_order_release); return;
    }
    if (!restarted && previous && identity - previous > 1) {
        ++counts.identity_gaps; counts.identity_missing += identity - previous - 1;
    }
    if (!previous) counts.first_identity = identity;
    saw_bad_length = false;
    counts.last_identity = identity; counts.last_sensor_ns = sensor; counts.last_vendor_ns = vendor;
    PTJMeta meta{};
    meta.session_id = session; meta.source_seq = identity; meta.raw_identity = identity;
    meta.sensor_ns = sensor; meta.vendor_ns = vendor;
    // This camera5 composite exposes ONE parent sensor timestamp, not separate eye exposures.
    meta.eye0_sensor_ns = sensor; meta.eye1_sensor_ns = sensor; meta.mouth_sensor_ns = sensor;
    meta.reserved = uint32_t(capture_epoch);
    association.observe(meta);
    PTJSource* target = source;
    CameraSubmit function = submit;
    CameraSubmitStream streams = submit_stream;
    ++flight;
    lock.unlock();
    // Native synchronously protects only subscribed lanes; none escape this callback.
    static constexpr uint32_t lanes[] = {2, 0, 1};
    for (uint32_t stream = 0; stream < (streams ? PTJ_STREAMS : 1u); ++stream) {
        const uint8_t* lane = pixels + lanes[stream] * PTJ_WIDTH;
        const int result = streams ? streams(target, stream, lane, 1600, &meta)
                                   : function(target, lane, 1600, &meta);
        ++counts.submitted;
        switch (result) {
            case PTJ_ACCEPTED: ++counts.accepted; break;
            case PTJ_NO_SUBSCRIBER: ++counts.no_subscriber; break;
            case PTJ_DUPLICATE: ++counts.native_duplicate; break;
            case PTJ_BUSY: ++counts.native_busy; break;
            case PTJ_FULL: ++counts.native_full; break;
            case PTJ_STOPPED: ++counts.native_stopped; break;
            default: ++counts.native_error; break;
        }
    }
    // The control thread NEVER holds this lock across hook, dlopen, network, stop or destroy.
    // Predicate update under the same mutex prevents lost wakeups in detach_and_drain.
    lock.lock(); --flight; lock.unlock(); drained.notify_all();
}
void CameraBridge::set_audited(bool audited) {
    std::lock_guard<std::mutex> lock(gate);
    audited_camera5 = audited;
}
void CameraBridge::on_stock(const PTJStockRecord& input) {
    std::unique_lock<std::mutex> lock(gate, std::try_to_lock);
    if (!lock.owns_lock() || !accepting.load(std::memory_order_acquire) || !stock_submit) return;
    PTJStockRecord label = input;
    const uint64_t input_vendor = input.vendor_ns, input_identity = input.raw_identity;
    const bool same_context = (!input.capture_session_id || input.capture_session_id == session) &&
        (!input.service_generation || input.service_generation == service_generation);
    const bool captured_input = input.reserved[0] == PTJ_STOCK_INPUT_IDENTITY_V1;
    label.capture_session_id = session;
    label.service_generation = service_generation;
    label.reserved[0] = label.reserved[1] = 0;
    // Audited OS5.13.7: input+100/108/110 = camera5 vendor/sensor/identity.
    // Rebased replay timestamps cannot substitute for matching all three values.
    const auto clock = audited_camera5 && captured_input && same_context
        ? StockAssociation::InputClock::Camera5ParentSensor : StockAssociation::InputClock::Unproven;
    association.associate(label, clock, input_vendor, input_identity);
    stock_submit(source, &label); // Tiny bounded copy; no image slot is touched.
}
void CameraBridge::detach_and_drain() {
    accepting.store(0, std::memory_order_release);
    std::unique_lock<std::mutex> lock(gate);
    drained.wait(lock, [&] { return flight.load(std::memory_order_relaxed) == 0; });
    source = nullptr; submit = nullptr; submit_stream = nullptr;
    get_capture_epoch = nullptr; advance_capture_epoch = nullptr; session = 0;
    stock_submit = nullptr; service_generation = 0; audited_camera5 = false; association.clear();
}
CameraStats CameraBridge::snapshot() const {
    CameraStats s{};
    s.armed = accepting.load(std::memory_order_acquire) != 0;
    s.epoch = accepting.load(std::memory_order_acquire);
    s.in_flight = flight.load(std::memory_order_relaxed);
    s.identity_fault = fault.load(std::memory_order_acquire);
#define CAMERA_LOAD(n) s.n = counts.n.load(std::memory_order_relaxed);
    CAMERA_COUNTERS(CAMERA_LOAD)
#undef CAMERA_LOAD
    return s;
}
