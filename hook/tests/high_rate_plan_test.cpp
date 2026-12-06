#include "../src/expression/high_rate_plan.h"

#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace {

using namespace expression_high_rate;

unsigned checks = 0;

void check(bool condition, const char* message) {
    ++checks;
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

template <class T>
void write_field(Mat& m, size_t offset, T value) {
    std::memcpy(reinterpret_cast<unsigned char*>(&m) + offset, &value, sizeof(value));
}

Mat make_external_mat(void* pixels, int rows = 400, int cols = 400, void* umat_u = nullptr) {
    Mat m {};
    write_field<int>(m, 4, 2);           // dims = 2
    write_field<int>(m, 8, rows);        // rows
    write_field<int>(m, 0xc, cols);      // cols
    write_field<void*>(m, 0x10, pixels); // data
    write_field<void*>(m, 0x38, umat_u); // UMatData* u (null for externally borrowed camera Mat)
    return m;
}

} // namespace

int main() {
    unsigned char fake_pixels[16] = {1};
    // Externally borrowed camera Mat: valid pixels at +0x10, null UMatData* at +0x38.
    const Mat eye0 = make_external_mat(fake_pixels, 400, 400, nullptr);
    const Mat eye1 = make_external_mat(fake_pixels, 400, 400, nullptr);
    const Mat mouth = make_external_mat(fake_pixels, 400, 400, nullptr);
    const Mat empty = make_external_mat(nullptr, 400, 400, nullptr);
    const Mat zero_dim = make_external_mat(fake_pixels, 0, 400, nullptr);

    check(mat_has_pixels(&eye0), "externally borrowed Mat with u==nullptr is valid");
    check(!mat_has_pixels(&empty), "Mat with data==nullptr is rejected");
    check(!mat_has_pixels(&zero_dim), "Mat with rows==0 is rejected");
    check(!mat_has_pixels(nullptr), "null Mat pointer is rejected");

    const uint64_t t1[3] = {1000000000ULL, 1000000000ULL, 1000000000ULL};
    const uint64_t t2[3] = {1011111111ULL, 1011111111ULL, 1011111111ULL};

    // 1. Both enabled (90/90) with externally borrowed Mats -> both run.
    {
        RateConfig rates {};
        rates.eye_hz = 90; rates.mouth_hz = 90;
        rates.eye_enabled = true; rates.mouth_enabled = true;
        DispatchClockState state {};
        DispatchPlan p = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t1);
        check(p.eye_run && p.mouth_run && p.both_run && !p.skipped, "both enabled runs dual with external Mats");
    }

    // 2. Eye only (eye=1, mouth=0) with externally borrowed Mats -> eye_run only.
    {
        RateConfig rates {};
        rates.eye_hz = 90; rates.mouth_hz = 0;
        rates.eye_enabled = true; rates.mouth_enabled = false;
        DispatchClockState state {};
        DispatchPlan p = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t1);
        check(p.eye_run && !p.mouth_run && !p.both_run && !p.skipped, "eye-only runs eye with external Mats");
    }

    // 3. Mouth only (eye=0, mouth=1) with externally borrowed Mats -> mouth_run only even if eye Mats are empty.
    {
        RateConfig rates {};
        rates.eye_hz = 0; rates.mouth_hz = 90;
        rates.eye_enabled = false; rates.mouth_enabled = true;
        DispatchClockState state {};
        DispatchPlan p = plan_dispatch(rates, state, &empty, &empty, &mouth, t1);
        check(!p.eye_run && p.mouth_run && !p.both_run && !p.skipped, "mouth-only runs mouth with external Mat");
    }

    // 4. Both disabled (eye=0, mouth=0) -> skipped.
    {
        RateConfig rates {};
        rates.eye_hz = 0; rates.mouth_hz = 0;
        rates.eye_enabled = false; rates.mouth_enabled = false;
        DispatchClockState state {};
        DispatchPlan p = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t1);
        check(!p.eye_run && !p.mouth_run && !p.both_run && p.skipped, "both disabled skips both models");
    }

    // 5. Decoupled rates: mouth_hz (90) > eye_hz (30) -> first frame runs dual, second frame (+11.1ms) runs mouth-only.
    {
        RateConfig rates {};
        rates.eye_hz = 30; rates.mouth_hz = 90;
        rates.eye_enabled = true; rates.mouth_enabled = true;
        DispatchClockState state {};
        DispatchPlan p1 = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t1);
        check(p1.eye_run && p1.mouth_run && p1.both_run, "30/90 frame 1 runs both");
        state.eye_sources[0] = t1[0]; state.eye_sources[1] = t1[1]; state.has_eye_sources = true;
        state.mouth_source = t1[2]; state.has_mouth_source = true;
        DispatchPlan p2 = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t2);
        check(!p2.eye_run && p2.mouth_run && !p2.both_run && !p2.skipped, "30/90 frame 2 runs mouth-only");
    }

    // 6. Blocked owner never runs either model and is not marked skipped.
    {
        RateConfig rates {};
        rates.eye_hz = 90; rates.mouth_hz = 90;
        rates.eye_enabled = true; rates.mouth_enabled = true;
        DispatchClockState state {};
        state.blocked = true;
        DispatchPlan p = plan_dispatch(rates, state, &eye0, &eye1, &mouth, t1);
        check(!p.eye_run && !p.mouth_run && !p.skipped, "blocked owner neither runs nor skips");
    }

    std::printf("%u high-rate dispatch plan checks passed\n", checks);
    return 0;
}
