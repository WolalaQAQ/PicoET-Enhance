#include "runtime_settings_file.h"
#include "root_file.h"
#include <array>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/xattr.h>
#include <unistd.h>

namespace picoet_runtime {
namespace {

constexpr const char kStateDir[] = "/data/adb/picoet-enhance";
constexpr const char kTargetDir[] = "/data/local/tmp";
constexpr const char kShellContext[] = "u:object_r:shell_data_file:s0";

// Read a small root-owned setting file using the exact same length bound as the hook.
// Returns true if readable (exists=true), missing (exists=false), or untrusted/oversized
// when fallback_on_untrusted is true (exists=false so caller falls back to safe default,
// matching libpicoet_hook.so runtime behavior).
bool read_small_root_file(const char* path, std::string& content, bool& exists,
                          bool fallback_on_untrusted, std::string& error) {
    exists = false;
    content.clear();
    const int fd = picoet_open_root_file(path, O_RDONLY, 0);
    if (fd < 0) {
        if (errno == ENOENT || (fallback_on_untrusted && errno == EPERM)) return true;
        error = std::string(path) + ": " + std::strerror(errno);
        return false;
    }
    char buf[kMaxSmallFileBytes + 2];
    size_t total = 0;
    ssize_t n = 0;
    while (total < sizeof(buf) && (n = read(fd, buf + total, sizeof(buf) - total)) != 0) {
        if (n < 0) {
            if (errno == EINTR) continue;
            const int saved = errno;
            close(fd);
            error = std::string(path) + ": " + std::strerror(saved);
            return false;
        }
        total += static_cast<size_t>(n);
    }
    close(fd);
    if (total > kMaxSmallFileBytes) {
        if (fallback_on_untrusted) return true;
        error = std::string(path) + ": exceeds 64 bytes";
        return false;
    }
    exists = true;
    content.assign(buf, total);
    return true;
}

bool prepare_state_dir(std::string& error) {
    if (mkdir(kStateDir, 0700) != 0 && errno != EEXIST) {
        error = std::string("cannot create state directory: ") + std::strerror(errno);
        return false;
    }
    struct stat st {};
    if (lstat(kStateDir, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != 0 || (st.st_mode & 0022)) {
        error = "invalid state directory permissions";
        return false;
    }
    return true;
}

// Verify an existing destination leaf is safe to atomically replace.
// Rejects symlinks, FIFOs, hardlinks, and non-root owners. Permits replacing a
// legacy root-owned regular file with overly broad mode bits (e.g. 0666) by
// atomically renaming a freshly created 0644 shell_data_file inode over it.
bool destination_replaceable(const char* path, std::string& error) {
    struct stat st {};
    if (lstat(path, &st) != 0) {
        if (errno == ENOENT) return true;
        error = std::string(path) + ": " + std::strerror(errno);
        return false;
    }
    if (!S_ISREG(st.st_mode) || st.st_uid != 0 || st.st_nlink != 1) {
        error = std::string(path) + ": unsafe destination file";
        return false;
    }
    return true;
}

bool file_already_matches(const char* path, const std::string& value) {
    const int existing = picoet_open_root_file(path, O_RDONLY, 0);
    if (existing < 0) return false;
    char current[kMaxSmallFileBytes + 2], label[64];
    const ssize_t n = read(existing, current, sizeof(current));
    const ssize_t label_len = fgetxattr(existing, "security.selinux", label, sizeof(label));
    close(existing);
    return n == static_cast<ssize_t>(value.size()) &&
           std::memcmp(current, value.data(), value.size()) == 0 &&
           label_len == static_cast<ssize_t>(sizeof(kShellContext)) &&
           std::memcmp(label, kShellContext, sizeof(kShellContext)) == 0;
}

struct StagedFile {
    const char* dest = nullptr;
    std::string tmp;
    std::string rollback_tmp;
    bool needed = false;
    bool had_original = false;
    bool committed = false;
};

bool write_temp_file(const char* dest, const std::string& value, std::string& tmp_out, std::string& error) {
    char tmpl[] = "/data/adb/picoet-enhance/setting.XXXXXX";
    const int fd = mkstemp(tmpl);
    if (fd < 0) {
        error = std::string("cannot create temp file: ") + std::strerror(errno);
        return false;
    }
    bool ok = fsetxattr(fd, "security.selinux", kShellContext, sizeof(kShellContext), 0) == 0 &&
              fchmod(fd, 0644) == 0;
    size_t written = 0;
    while (ok && written < value.size()) {
        const ssize_t count = write(fd, value.data() + written, value.size() - written);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) ok = false;
        else written += static_cast<size_t>(count);
    }
    if (ok) ok = fsync(fd) == 0;
    int saved_errno = errno;
    if (close(fd) != 0 && ok) {
        ok = false;
        saved_errno = errno;
    }
    if (!ok) {
        unlink(tmpl);
        error = std::string(dest) + ": " + std::strerror(saved_errno);
        return false;
    }
    tmp_out = tmpl;
    return true;
}

bool stage_setting_file(StagedFile& item, const std::string& value, std::string& error) {
    if (!destination_replaceable(item.dest, error)) return false;
    if (file_already_matches(item.dest, value)) {
        item.needed = false;
        return true;
    }
    std::string original;
    bool exists = false;
    if (!read_small_root_file(item.dest, original, exists, true, error)) return false;
    if (!write_temp_file(item.dest, value, item.tmp, error)) return false;
    if (exists) {
        if (!write_temp_file(item.dest, original, item.rollback_tmp, error)) {
            unlink(item.tmp.c_str());
            item.tmp.clear();
            return false;
        }
        item.had_original = true;
    }
    item.needed = true;
    return true;
}

template <size_t N>
void cleanup_staged(std::array<StagedFile, N>& staged) {
    for (auto& item : staged) {
        if (!item.tmp.empty()) {
            unlink(item.tmp.c_str());
            item.tmp.clear();
        }
        if (!item.rollback_tmp.empty()) {
            unlink(item.rollback_tmp.c_str());
            item.rollback_tmp.clear();
        }
        item.needed = false;
    }
}

template <size_t N>
std::string rollback_committed(std::array<StagedFile, N>& staged) {
    std::string failures;
    for (size_t i = staged.size(); i-- > 0;) {
        auto& item = staged[i];
        if (!item.committed) continue;
        int rc = 0;
        if (item.had_original) {
            rc = rename(item.rollback_tmp.c_str(), item.dest);
            if (rc == 0) item.rollback_tmp.clear();
        } else {
            rc = unlink(item.dest);
            if (rc != 0 && errno == ENOENT) rc = 0;
        }
        if (rc != 0) {
            if (!failures.empty()) failures += ", ";
            failures += std::string(item.dest) + " (" + std::strerror(errno) + ")";
        }
        item.committed = false;
    }
    return failures;
}

void sync_target_dir() {
    const int dir = open(kTargetDir, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dir >= 0) {
        fsync(dir);
        close(dir);
    }
}

} // namespace

bool read_runtime_settings(Settings& out, std::string& error) {
    Settings s;
    std::string text;
    bool exists = false;

    if (!read_small_root_file(kModeFile, text, exists, true, error)) return false;
    if (exists && text.find('\0') == std::string::npos) {
        const std::string mode = trim_whitespace(text);
        s.mode = (mode == "dual") ? "dual" : "off";
    } else {
        s.mode = "off";
    }

    if (!read_small_root_file(kGateFile, text, exists, true, error)) return false;
    bool pupil_gate = kDefaultPupilGate;
    if (exists && parse_bool_file(text, pupil_gate)) s.pupil_gate = pupil_gate;
    else s.pupil_gate = kDefaultPupilGate;

    if (!read_small_root_file(kIndependentEyesFile, text, exists, true, error)) return false;
    bool independent_eyes = kDefaultIndependentEyes;
    if (exists && parse_bool_file(text, independent_eyes)) s.independent_eyes = independent_eyes;
    else s.independent_eyes = kDefaultIndependentEyes;

    if (!read_small_root_file(kEyeTrackingFile, text, exists, true, error)) return false;
    bool eye_tracking = kDefaultEyeTracking;
    if (exists && parse_bool_file(text, eye_tracking)) s.eye_tracking = eye_tracking;
    else s.eye_tracking = kDefaultEyeTracking;

    if (!read_small_root_file(kMouthTrackingFile, text, exists, true, error)) return false;
    bool mouth_tracking = kDefaultMouthTracking;
    if (exists && parse_bool_file(text, mouth_tracking)) s.mouth_tracking = mouth_tracking;
    else s.mouth_tracking = kDefaultMouthTracking;

    if (!read_small_root_file(kEyeHzFile, text, exists, true, error)) return false;
    uint32_t eye_hz = kDefaultEyeHz;
    if (exists && parse_frequency_file(text, eye_hz)) s.eye_hz = eye_hz;
    else s.eye_hz = kDefaultEyeHz;

    if (!read_small_root_file(kMouthHzFile, text, exists, true, error)) return false;
    uint32_t mouth_hz = kDefaultMouthHz;
    if (exists && parse_frequency_file(text, mouth_hz)) s.mouth_hz = mouth_hz;
    else s.mouth_hz = kDefaultMouthHz;

    if (!read_small_root_file(kNpuProfileFile, text, exists, true, error)) return false;
    uint32_t profile = kDefaultNpuProfile;
    if (exists && parse_npu_profile_file(text, profile)) s.npu_profile = profile;
    else s.npu_profile = kDefaultNpuProfile;

    out = s;
    error.clear();
    return true;
}

bool write_runtime_params(const Settings& settings, std::string& error) {
    if (settings.eye_hz < kMinHz || settings.eye_hz > kMaxHz ||
        settings.mouth_hz < kMinHz || settings.mouth_hz > kMaxHz ||
        !valid_npu_profile(settings.npu_profile)) {
        error = "invalid runtime settings";
        return false;
    }
    if (!prepare_state_dir(error)) return false;

    std::array<StagedFile, 6> staged = {{
        {kEyeHzFile, "", "", false, false, false},
        {kMouthHzFile, "", "", false, false, false},
        {kNpuProfileFile, "", "", false, false, false},
        {kIndependentEyesFile, "", "", false, false, false},
        {kEyeTrackingFile, "", "", false, false, false},
        {kMouthTrackingFile, "", "", false, false, false},
    }};
    const std::array<std::string, 6> values = {{
        std::to_string(settings.eye_hz) + "\n",
        std::to_string(settings.mouth_hz) + "\n",
        std::string(npu_profile_name(settings.npu_profile)) + "\n",
        std::string(settings.independent_eyes ? "1\n" : "0\n"),
        std::string(settings.eye_tracking ? "1\n" : "0\n"),
        std::string(settings.mouth_tracking ? "1\n" : "0\n"),
    }};

    // Stage all replacement and rollback snapshots before renaming any destination leaf.
    for (size_t i = 0; i < staged.size(); ++i) {
        if (!stage_setting_file(staged[i], values[i], error)) {
            cleanup_staged(staged);
            return false;
        }
    }
    bool any_renamed = false;
    for (size_t i = 0; i < staged.size(); ++i) {
        if (!staged[i].needed) continue;
        if (rename(staged[i].tmp.c_str(), staged[i].dest) != 0) {
            const int saved = errno;
            const std::string rollback_err = rollback_committed(staged);
            cleanup_staged(staged);
            if (any_renamed) sync_target_dir();
            error = std::string(staged[i].dest) + ": " + std::strerror(saved);
            if (!rollback_err.empty()) error += "; rollback failed: " + rollback_err;
            return false;
        }
        staged[i].tmp.clear();
        staged[i].needed = false;
        staged[i].committed = true;
        any_renamed = true;
    }
    cleanup_staged(staged);
    if (any_renamed) sync_target_dir();
    error.clear();
    return true;
}

} // namespace picoet_runtime
