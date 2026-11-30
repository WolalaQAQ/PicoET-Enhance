#pragma once
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>

struct TrackingResult {
    int32_t transport = 0, binder = 0, service = 0;
    bool ok() const { return !transport && !binder && !service; }
};
struct TrackingSnapshot {
    uint64_t wanted = 0, active = 0, busy = 0, transitions = 0;
    TrackingResult result;
};
using TrackingOperation = std::function<TrackingResult(bool)>;
TrackingOperation tracking_operation();

// One service lease for the union of camera consumers. Binder cold starts never
// block the IPC heartbeat. Failed START or STOP transitions retry every 2 seconds.
struct StallWatchdog {
    static constexpr uint64_t STALL_NS = 2000000000ULL;
    uint64_t camera_ns = 0, stock_ns = 0, eye_ns = 0, last_reassert_ns = 0;
    uint64_t last_camera = 0, last_stock = 0, last_eye = 0;
    bool prev_wanted = false, prev_image = false, prev_stock = false, prev_eye = false;

    bool check(uint64_t now, bool image_wanted, bool stock_wanted, bool eye_wanted,
               uint64_t camera_calls, uint64_t stock_calls, uint64_t eye_received,
               bool demand_busy, bool demand_active) {
        const bool wanted = image_wanted || stock_wanted || eye_wanted;
        const bool image_started = image_wanted && !prev_image;
        if ((wanted && !prev_wanted) || image_started) {
            camera_ns = now; last_camera = camera_calls;
            if (wanted && !prev_wanted) last_reassert_ns = now;
        } else if (camera_calls != last_camera) {
            last_camera = camera_calls; camera_ns = now;
        }
        if (stock_wanted && !prev_stock) {
            stock_ns = now; last_stock = stock_calls;
        } else if (stock_calls != last_stock) {
            last_stock = stock_calls; stock_ns = now;
        }
        if (eye_wanted && !prev_eye) {
            eye_ns = now; last_eye = eye_received;
        } else if (eye_received != last_eye) {
            last_eye = eye_received; eye_ns = now;
        }
        prev_wanted = wanted; prev_image = image_wanted; prev_stock = stock_wanted; prev_eye = eye_wanted;
        if (!wanted || demand_busy || !demand_active) {
            last_reassert_ns = now;
            return false;
        }
        auto fresh = [&](uint64_t ts) { return now <= ts || now - ts < STALL_NS; };
        const bool camera3_alive = fresh(camera_ns);
        bool healthy = false;
        if (image_wanted) healthy = camera3_alive;
        else if (stock_wanted) healthy = camera3_alive || fresh(stock_ns);
        else if (eye_wanted) healthy = camera3_alive || fresh(eye_ns);
        if (!healthy && now > last_reassert_ns && now - last_reassert_ns >= STALL_NS) {
            last_reassert_ns = now;
            return true;
        }
        return false;
    }
};

class TrackingDemand {
    mutable std::mutex mutex;
    std::condition_variable changed;
    bool desired = false, closing = false, need_start = false, retry_wait = false;
    uint64_t revision = 0, observed_revision = 0;
    TrackingSnapshot state;
    TrackingOperation operation;
    std::thread worker;
    void run();
public:
    explicit TrackingDemand(TrackingOperation action = tracking_operation());
    ~TrackingDemand() { stop(); }
    void want(bool value);
    void reassert();
    void stop();
    TrackingSnapshot snapshot() const;
};
