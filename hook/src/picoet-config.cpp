#include "expression/postprocessing_file.h"
#include "runtime_settings_file.h"
#include <cstdio>
#include <cstring>
#include <string>
#include <unistd.h>

using namespace expression_independent;

namespace {
bool read_stdin_limited(size_t limit, std::string& text, std::string& error) {
    char buffer[1024];
    size_t count;
    while ((count = std::fread(buffer, 1, sizeof(buffer), stdin)) > 0) {
        text.append(buffer, count);
        if (text.size() > limit) {
            error = "configuration exceeds size limit";
            return false;
        }
    }
    if (std::ferror(stdin)) {
        error = "stdin read failed";
        return false;
    }
    return true;
}
} // namespace

int main(int argc, char** argv) {
    if (getuid() != 0) { std::fprintf(stderr, "root permission required\n"); return 1; }
    if (argc != 2) {
        std::fprintf(stderr,
            "usage: picoet-config read|write|check|defaults|balanced|responsive|raw|"
            "module-read|module-check|module-write\n");
        return 2;
    }
    const std::string command(argv[1]);
    std::string error;

    if (command == "module-read" || command == "module-check" || command == "module-write") {
        picoet_runtime::Settings settings;
        bool ok = true;
        if (command == "module-read") {
            ok = picoet_runtime::read_runtime_settings(settings, error);
        } else {
            std::string text;
            if (!read_stdin_limited(picoet_runtime::kMaxSettingsBytes, text, error)) {
                std::fprintf(stderr, "%s\n", error.c_str());
                return 2;
            }
            ok = picoet_runtime::parse_settings(text, settings, error);
            if (ok && command == "module-write") {
                ok = picoet_runtime::write_runtime_params(settings, error);
            }
        }
        if (!ok) { std::fprintf(stderr, "%s\n", error.c_str()); return 1; }
        std::fputs(picoet_runtime::format_settings(settings).c_str(), stdout);
        return 0;
    }

    PostProcessingConfig config;
    bool ok = true;
    if (command == "read") ok = read_postprocessing_file(config, error);
    else if (command == "balanced") config = balanced_postprocessing();
    else if (command == "responsive") config = responsive_postprocessing();
    else if (command == "raw") config = raw_postprocessing();
    else if (command == "defaults") { }
    else if (command == "write" || command == "check") {
        std::string text;
        if (!read_stdin_limited(kPostProcessingMaxBytes, text, error)) {
            std::fprintf(stderr, "%s\n", error.c_str());
            return 2;
        }
        ok = parse_postprocessing(text, config, error);
        if (ok && command == "write") ok = write_postprocessing_file(config, error);
    } else { std::fprintf(stderr, "unknown command\n"); return 2; }
    if (!ok) { std::fprintf(stderr, "%s\n", error.c_str()); return 1; }
    std::fputs(format_postprocessing(config).c_str(), stdout);
    return 0;
}
