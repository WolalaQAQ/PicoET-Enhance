#include "camera_bridge.h"
#include "guard_spec.h"
#include "control_message.h"
#include "stock_input.h"
#include "tracking_demand.h"
#define EXPORT extern "C" __declspec(dllexport)
EXPORT CameraBridge* camtest_create() { return new CameraBridge; }
EXPORT void camtest_destroy(CameraBridge* b) { b->detach_and_drain(); delete b; }
EXPORT void camtest_arm(CameraBridge* b, PTJSource* s, uint64_t session, CameraSubmit fn) { b->arm(s, session, fn); }
EXPORT void camtest_arm_streams(CameraBridge* b, PTJSource* s, uint64_t session, CameraSubmitStream fn) {
    b->arm(s, session, nullptr, nullptr, 0, false, fn);
}
EXPORT void camtest_arm_cycles(CameraBridge* b, PTJSource* s, uint64_t session, CameraSubmit fn, CameraEpoch epoch) {
    b->arm(s, session, fn, nullptr, 0, false, nullptr, epoch);
}
EXPORT void camtest_arm_cycles_ext(CameraBridge* b, PTJSource* s, uint64_t session, CameraSubmit fn,
                                   CameraEpoch epoch, CameraAdvanceEpoch advance) {
    b->arm(s, session, fn, nullptr, 0, false, nullptr, epoch, advance);
}
using TestTracking = int (*)(uint32_t);
EXPORT TrackingDemand* demandtest_create(TestTracking fn) {
    return new TrackingDemand([fn](bool start) { return TrackingResult{fn(start), 0, 0}; });
}
EXPORT void demandtest_want(TrackingDemand* d, uint32_t wanted) { d->want(wanted != 0); }
EXPORT void demandtest_reassert(TrackingDemand* d) { d->reassert(); }
EXPORT StallWatchdog* watchdogtest_create() { return new StallWatchdog(); }
EXPORT int watchdogtest_check(StallWatchdog* w, uint64_t now, uint32_t image_wanted, uint32_t stock_wanted,
                              uint32_t eye_wanted, uint64_t camera_calls, uint64_t stock_calls,
                              uint64_t eye_received, uint32_t demand_busy, uint32_t demand_active) {
    return w->check(now, image_wanted != 0, stock_wanted != 0, eye_wanted != 0,
                    camera_calls, stock_calls, eye_received, demand_busy != 0, demand_active != 0) ? 1 : 0;
}
EXPORT void watchdogtest_destroy(StallWatchdog* w) { delete w; }
EXPORT void demandtest_snapshot(TrackingDemand* d, TrackingSnapshot* s) { *s = d->snapshot(); }
EXPORT void demandtest_stop(TrackingDemand* d) { d->stop(); }
EXPORT void demandtest_destroy(TrackingDemand* d) { delete d; }
EXPORT void camtest_arm_stock(CameraBridge* b, PTJSource* s, uint64_t session, uint64_t generation,
                               CameraSubmit images, StockSubmit labels, int audited) {
    b->arm(s, session, images, labels, generation, audited != 0);
}
EXPORT void camtest_stock(CameraBridge* b, const PTJStockRecord* record) { b->on_stock(*record); }
EXPORT void camtest_pipeline_stock(CameraBridge* b, const void* execution_input, const PTJStockRecord* record) {
    PTJStockRecord input = *record;
    auto identity = expression_independent::capture_mouth_input_identity(execution_input);
    input.stock_input_ns = identity.sensor_ns;
    prepare_stock_input_record(input, identity);
    b->on_stock(input);
}
EXPORT uint64_t camtest_ticket(CameraBridge* b) { return b->ticket(); }
EXPORT void camtest_frame(CameraBridge* b, uint64_t epoch, const void* listener, const void* frame) {
    b->on_frame(epoch, listener, frame);
}
EXPORT void camtest_detach(CameraBridge* b) { b->detach_and_drain(); }
EXPORT void camtest_stats(CameraBridge* b, CameraStats* stats) { *stats = b->snapshot(); }
EXPORT int camtest_guard(const uint8_t* window, uint32_t patched) {
    return patched ? CameraGuard::patched(window) : CameraGuard::original(window);
}
EXPORT int camtest_command(const char* line, uint64_t owner, uint64_t previous, uint64_t* id, int* operation) {
    CameraCommand cmd{};
    int result = parse_camera_control(line, owner, previous, *id, cmd);
    *operation = cmd == CameraCommand::Start ? 1 : 2;
    return result;
}
