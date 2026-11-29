#include "../src/panel_protocol.h"
#include <cstdio>
#include <cstdlib>
using namespace picoet_panel;
unsigned checks;
void check(bool value) { ++checks; if (!value) std::exit(1); }
int main() {
    const std::string prefix = "PPC1\n12345678-abcd-1234-abcd-123456789abc\n";
    Request request;
    const char* tuning_actions[] = {"read", "defaults", "balanced", "responsive", "raw", "check", "write", "apply"};
    const char* camera_actions[] = {"camera-status", "camera-on", "camera-off", "camera-results-on", "camera-results-off",
                                    "camera-eyes-on", "camera-eyes-off"};
    const char* module_actions[] = {"module-status", "module-apply"};

    for (const auto* action : tuning_actions) {
        check(parse_for_lane(Lane::Tuning, prefix + action + "\n", request) && request.action == action);
        check(!parse_for_lane(Lane::Camera, prefix + action + "\n", request));
        check(!parse_for_lane(Lane::Module, prefix + action + "\n", request));
    }
    for (const auto* action : camera_actions) {
        check(parse_for_lane(Lane::Camera, prefix + action + "\n", request) && request.action == action);
        check(!parse_for_lane(Lane::Tuning, prefix + action + "\n", request));
        check(!parse_for_lane(Lane::Module, prefix + action + "\n", request));
    }
    for (const auto* action : module_actions) {
        check(parse_for_lane(Lane::Module, prefix + action + "\n", request) && request.action == action);
        check(!parse_for_lane(Lane::Tuning, prefix + action + "\n", request));
        check(!parse_for_lane(Lane::Camera, prefix + action + "\n", request));
    }

    for (const auto* action : {"sh", "read; id", "--force", "", "read\napply", "module-write"}) check(!parse(prefix + action + "\n", request));
    check(!parse("PPC1\n../../arbitrary\nwrite\n", request));
    check(!parse(prefix + "apply\nsh arbitrary", request));
    check(!parse(prefix + "module-status\nversion=1\n", request));
    check(!parse(prefix + "write\n" + std::string(16385, 'a'), request));
    check(!parse(prefix + "write\n" + std::string("a\0b", 3), request));
    check(parse_for_lane(Lane::Tuning, prefix + "write\nversion=1\neye.enabled=1\n", request));
    check(request.configuration == "version=1\neye.enabled=1\n");
    check(parse_for_lane(Lane::Module, prefix + "module-apply\nversion=1\nmode=dual\neye_hz=60\nmouth_hz=45\nnpu_profile=low_balanced\n", request));
    check(request.action == "module-apply" && request.configuration.find("npu_profile=low_balanced") != std::string::npos);
    check(reply(request, true, "saved") == "PPR1\n12345678-abcd-1234-abcd-123456789abc\n0\nsaved");
    check(reply(request, false, "failed").find("\n1\nfailed") != std::string::npos);
    std::printf("%u fixed panel protocol checks passed\n", checks);
}
