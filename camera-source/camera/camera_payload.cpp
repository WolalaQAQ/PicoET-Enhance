// PICO OS5.13.7 camera5 adapter. Constructor starts ONLY idle control.
#include "camera_bridge.h"
#include "guard_spec.h"
#include "control_message.h"
#include "stock_status.h"
#include "shadowhook.h"
#include <android/log.h>
#include <cerrno>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <link.h>
#include <poll.h>
#include <pthread.h>
#include <sys/inotify.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

extern "C" __attribute__((visibility("default")))
const char picoet_camera_jpeg_version[] = "camera5-lan-jpeg95-r3-20261117";

namespace {
#define U(x) static_cast<unsigned long long>(x)
CameraBridge& bridge() { static CameraBridge value; return value; }
struct API {
    int (*start)(const PTJConfig*, PTJSource**) = nullptr;
    uint64_t (*session_id)(const PTJSource*) = nullptr;
    CameraSubmit submit = nullptr;
    CameraSubmitStream submit_stream = nullptr;
    CameraEpoch capture_epoch = nullptr;
    CameraAdvanceEpoch advance_capture_epoch = nullptr;
    StockSubmit stock = nullptr;
    decltype(&ptj_submit_eye) eye = nullptr;
    int (*stats)(const PTJSource*, PTJStats*) = nullptr;
    int (*stream_stats)(const PTJSource*, uint32_t, PTJStats*) = nullptr;
    void (*stop)(PTJSource*) = nullptr;
    void (*destroy)(PTJSource*) = nullptr;
} api;
void* video_library = nullptr;
PTJSource* video = nullptr;
PTJStats video_stats{};
PTJStats stream_stats[PTJ_STREAMS]{};
void (*set_stock_sink)(PTJStockSink, void*) = nullptr;
void (*set_eye_sink)(PTJEyeSink, void*) = nullptr;
bool stock_sink_registered = false;
bool stock_input_identity_supported = false;
void stock_callback(void*, const PTJStockRecord* record) { if (record) bridge().on_stock(*record); }
void eye_callback(void* source, const PTJEyeRecord* record) { api.eye(static_cast<PTJSource*>(source), record); }
uintptr_t service_base = 0;
void* intercept_handle = nullptr;
uint8_t owned_window[32]{};
uint64_t file_fnv = 0, start_ticks = 0, owner_id = 0, command_id = 0, starts = 0;
int hook_status = 0, hook_errno = 0, rollback_result = 0, command_result = 0;
const char* hook_stage = "not_installed";
const char* state = "idle";
char root[768]{}, error[512]{}, hook_error[512]{}, last_command[256]{};
uint64_t rejected_owner = 0, status_failures = 0;

uint64_t now_ns() {
    timespec t{}; clock_gettime(CLOCK_MONOTONIC, &t);
    return uint64_t(t.tv_sec) * 1000000000ULL + uint64_t(t.tv_nsec);
}
void log(const char* format, ...) {
    char line[1024]; va_list args; va_start(args, format);
    vsnprintf(line, sizeof(line), format, args); va_end(args);
    __android_log_print(ANDROID_LOG_INFO, "PicoCameraJPEG", "%s", line);
}
void set_error(int result, const char* format, ...) {
    command_result = result;
    va_list args; va_start(args, format); vsnprintf(error, sizeof(error), format, args); va_end(args);
    log("%s", error);
}
struct Json {
    char text[16384]{};
    size_t used = 0;
    void add(const char* format, ...) {
        va_list args; va_start(args, format);
        int n = vsnprintf(text + used, sizeof(text) - used, format, args); va_end(args);
        if (n > 0 && size_t(n) < sizeof(text) - used) used += size_t(n);
    }
    void string(const char* s) {
        add("\"");
        for (; *s; ++s) {
            if (*s == '"' || *s == '\\') add("\\%c", *s);
            else if (static_cast<unsigned char>(*s) < 32) add("\\u%04x", unsigned(*s));
            else add("%c", *s);
        }
        add("\"");
    }
};
bool publish(const Json& json) {
    char path[1024], temporary[1024];
    snprintf(path, sizeof(path), "%s/camera-status.json", root);
    snprintf(temporary, sizeof(temporary), "%s/camera-status.tmp", root);
    int fd = open(temporary, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return false;
    size_t done = 0;
    while (done < json.used) {
        ssize_t n = write(fd, json.text + done, json.used - done);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        done += size_t(n);
    }
    bool ok = done == json.used;
    if (close(fd)) ok = false;
    if (ok && rename(temporary, path)) ok = false;
    if (!ok) unlink(temporary);
    return ok;
}
void status() {
    if (video) {
        for (uint32_t i = 0; i < PTJ_STREAMS; ++i) api.stream_stats(video, i, &stream_stats[i]);
        video_stats = stream_stats[PTJ_MOUTH];
    }
    bool any_subscribed = false;
    for (const auto& stream : stream_stats) any_subscribed |= stream.connected != 0;
    CameraStats camera = bridge().snapshot();
    Json j;
    j.add("{\"schema_version\":1,\"version\":\"%s\",\"pid\":%ld,\"start_ticks\":%llu,"
          "\"owner_id\":\"%016llx\",\"monotonic_ns\":%llu,\"state\":\"%s\","
          "\"command_id\":%llu,\"command_result\":%d,\"starts\":%llu,\"rejected_owner\":%llu,"
          "\"status_failures\":%llu,\"error\":",
          picoet_camera_jpeg_version, long(getpid()), U(start_ticks), U(owner_id), U(now_ns()), state,
          U(command_id), command_result, U(starts), U(rejected_owner), U(status_failures));
    j.string(error);
    j.add(",\"hook_status\":%d,\"hook_stage\":\"%s\",\"hook_errno\":%d,\"rollback_result\":%d,"
          "\"service_base\":\"0x%llx\",\"service_file_fnv1a64\":\"0x%016llx\",\"hook_error\":",
          hook_status, hook_stage, hook_errno, rollback_result, U(service_base), U(file_fnv));
    j.string(hook_error);
    j.add(",\"entry_offset\":%zu,\"camera_id\":5,\"port\":45681,\"lane\":2,\"stride\":1600,"
          "\"minimum_blob_bytes\":640000,\"maximum_blob_bytes\":2097152,"
          "\"source_seq_semantics\":\"vendor frame_identity at +48; no callback renumbering\","
          "\"image_time_semantics\":\"one camera5 composite parent sensor_ns copied to all three fields\","
          "\"independent_eye_times_available\":false,\"exposure_synchronization_proven\":false,"
          "\"inactive_until_subscribed\":%s,\"camera\":{\"armed\":%llu,\"epoch\":%llu,"
          "\"in_flight\":%llu,\"identity_fault\":%llu",
          CameraGuard::ENTRY, video && !any_subscribed ? "true" : "false",
          U(camera.armed), U(camera.epoch), U(camera.in_flight), U(camera.identity_fault));
#define CAMERA_JSON(n) j.add(",\"" #n "\":%llu", U(camera.n));
    CAMERA_COUNTERS(CAMERA_JSON)
#undef CAMERA_JSON
    j.add("},\"video\":{\"session_id\":%llu,\"running\":%llu,\"connected\":%llu,\"queue_in_use\":%llu",
          U(video_stats.session_id), U(video_stats.running), U(video_stats.connected), U(video_stats.queue_in_use));
#define VIDEO_JSON(n) j.add(",\"" #n "\":%llu", U(video_stats.n));
    PTJ_COUNTER_FIELDS(VIDEO_JSON)
#undef VIDEO_JSON
    const bool stock_available = video && stock_sink_registered && camera.armed && video_stats.running;
    const bool association_ready = stock_available && stock_input_identity_supported && hook_status == 1;
    j.add("},\"stock\":{\"protocol\":\"PSL1\",\"sink_registered\":%s,\"available\":%s,"
          "\"state\":\"%s\",\"association_ready\":%s,\"device_verified\":false,"
          "\"input_identity_version\":%u,\"required_main_payload_export\":\"picoet_set_stock_sink\","
          "\"required_identity_export\":\"picoet_stock_input_identity_version\"}",
          stock_sink_registered ? "true" : "false", stock_available ? "true" : "false",
          stock_capability_state(video != nullptr, stock_sink_registered, camera.armed != 0,
                                 video_stats.running != 0, stock_input_identity_supported),
           association_ready ? "true" : "false", stock_input_identity_supported ? 1u : 0u);
    j.add(",\"streams\":[");
    static const char* names[] = {"mouth", "eye_left", "eye_right"};
    static constexpr unsigned lanes[] = {2, 0, 1};
    for (uint32_t i = 0; i < PTJ_STREAMS; ++i) {
        const auto& stream = stream_stats[i];
        j.add("%s{\"id\":\"%s\",\"lane\":%u,\"port\":%u,\"running\":%llu,\"connected\":%llu,"
              "\"queue_in_use\":%llu,\"copy_count\":%llu,\"encoded\":%llu,\"sent_sources\":%llu}",
              i ? "," : "", names[i], lanes[i], 45681 + i, U(stream.running), U(stream.connected),
              U(stream.queue_in_use), U(stream.copy_count), U(stream.encoded), U(stream.sent_sources));
    }
    j.add("]}\n");
    if (!publish(j)) ++status_failures;
}
uint64_t process_start_ticks() {
    char text[2048];
    int fd = open("/proc/self/stat", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return 0;
    ssize_t n = read(fd, text, sizeof(text) - 1); close(fd);
    if (n <= 0) return 0;
    text[n] = 0;
    char* p = strrchr(text, ')');
    if (!p || p[1] != ' ') return 0;
    p += 2;
    for (int field = 3; field < 22; ++field) {
        p = strchr(p, ' '); if (!p) return 0;
        while (*p == ' ') ++p;
    }
    return strtoull(p, nullptr, 10);
}
int discover(dl_phdr_info* info, size_t, void*) {
    if (strcmp(info->dlpi_name, CameraGuard::SERVICE)) return 0;
    for (ElfW(Half) i = 0; i < info->dlpi_phnum; ++i) {
        const auto& p = info->dlpi_phdr[i];
        if (p.p_type == PT_LOAD && (p.p_flags & PF_X) && CameraGuard::ENTRY >= p.p_vaddr &&
            CameraGuard::ENTRY + sizeof(CameraGuard::BYTES) <= p.p_vaddr + p.p_memsz)
            service_base = info->dlpi_addr;
    }
    return 1;
}
bool fail_hook(const char* stage, const char* format, ...) {
    hook_status = -1; hook_stage = stage;
    va_list args; va_start(args, format);
    vsnprintf(hook_error, sizeof(hook_error), format, args); va_end(args);
    set_error(-1, "hook %s: %s", stage, hook_error);
    return false;
}
bool read_entry(uint8_t (&bytes)[32]) {
    // Original text mapping is execute-only. No mprotect or direct code dereference.
    int fd = open("/proc/self/mem", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    ssize_t n = pread(fd, bytes, sizeof(bytes), off_t(service_base + CameraGuard::ENTRY));
    int saved = n == ssize_t(sizeof(bytes)) ? 0 : (n < 0 ? errno : EIO);
    int closed = close(fd);
    if (saved) { errno = saved; return false; }
    return closed == 0;
}
void intercept(shadowhook_cpu_context_t* context, void*) {
    const uint64_t epoch = bridge().ticket();
    bridge().on_frame(epoch, reinterpret_cast<const void*>(context->regs[0]),
                    reinterpret_cast<const void*>(context->regs[1]));
    // Original instruction and listener continue normally; never modify saved registers/frame.
}
bool install() {
    if (hook_status < 0) { set_error(-1, "previous hook failure is terminal; no retry in this process"); return false; }
    if (hook_status == 1) {
        uint8_t bytes[32]{};
        if (!read_entry(bytes) || memcmp(bytes, owned_window, sizeof(bytes)))
            return fail_hook("owned_memory_guard", "installed camera hook window changed");
        return true;
    }
    dl_iterate_phdr(discover, nullptr);
    if (!service_base) return fail_hook("mapping_guard", "expected absolute service mapping unavailable");
    int fd = open(CameraGuard::SERVICE, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return fail_hook("file_guard", "open errno=%d", errno);
    uint8_t buffer[65536]; uint64_t hash = 14695981039346656037ULL; bool ok = true;
    for (;;) {
        ssize_t n = read(fd, buffer, sizeof(buffer));
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) { ok = false; break; }
        if (!n) break;
        for (ssize_t i = 0; i < n; ++i) hash = (hash ^ buffer[i]) * 1099511628211ULL;
    }
    uint8_t file_entry[32]{};
    ssize_t got = pread(fd, file_entry, sizeof(file_entry), off_t(CameraGuard::ENTRY));
    int closed = close(fd); file_fnv = hash;
    if (!ok || closed || hash != CameraGuard::FILE_FNV || got != ssize_t(sizeof(file_entry)) ||
        !CameraGuard::original(file_entry))
        return fail_hook("file_guard", "full-file FNV or entry32 mismatch got=%016llx", U(hash));
    uint8_t memory_entry[32]{};
    if (!read_entry(memory_entry)) return fail_hook("memory_read", "proc/self/mem errno=%d", errno);
    if (!CameraGuard::original(memory_entry))
        return fail_hook("memory_guard", "entry32 differs from original; same-site hook rejected");
    int rc = shadowhook_init(SHADOWHOOK_MODE_UNIQUE, false);
    hook_errno = shadowhook_get_errno();
    if (rc) return fail_hook("shadowhook_init", "rc=%d errno=%d", rc, hook_errno);
    void* library = shadowhook_dlopen(CameraGuard::SERVICE);
    void* symbol = library ? shadowhook_dlsym_dynsym(library, CameraGuard::SYMBOL) : nullptr;
    if (library) shadowhook_dlclose(library);
    void* entry = reinterpret_cast<void*>(service_base + CameraGuard::ENTRY);
    if (symbol != entry) return fail_hook("symbol_guard", "symbol=%p expected=%p", symbol, entry);
    intercept_handle = shadowhook_intercept_instr_addr(entry, intercept, nullptr,
                                                       SHADOWHOOK_INTERCEPT_WITH_FPSIMD_READ_WRITE);
    hook_errno = shadowhook_get_errno();
    if (!intercept_handle)
        return fail_hook("instruction_intercept", "errno=%d %s; no self-retry", hook_errno, shadowhook_to_errmsg(hook_errno));
    const bool post_read = read_entry(memory_entry);
    if (!post_read || !CameraGuard::patched(memory_entry)) {
        rollback_result = shadowhook_unintercept(intercept_handle);
        intercept_handle = nullptr;
        return fail_hook("rewrite_guard", "required B imm26 + unchanged28; rollback=%d", rollback_result);
    }
    memcpy(owned_window, memory_entry, sizeof(owned_window));
    hook_status = 1; hook_stage = "installed";
    log("camera5 hook installed at +0x36c1c; rewrite4 unchanged28; disarmed");
    return true;
}
bool load_video() {
    if (video_library) return true;
    char path[1024]; snprintf(path, sizeof(path), "%s/libptj_source.so", root);
    video_library = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!video_library) { set_error(-2, "video dlopen: %s", dlerror()); return false; }
#define RESOLVE(field, symbol) api.field = reinterpret_cast<decltype(api.field)>(dlsym(video_library, symbol));
    RESOLVE(start, "ptj_start") RESOLVE(session_id, "ptj_session_id") RESOLVE(submit, "ptj_submit")
    RESOLVE(stats, "ptj_get_stats") RESOLVE(stop, "ptj_stop") RESOLVE(destroy, "ptj_destroy")
    RESOLVE(stock, "ptj_submit_stock")
    RESOLVE(eye, "ptj_submit_eye")
    RESOLVE(submit_stream, "ptj_submit_stream") RESOLVE(stream_stats, "ptj_get_stream_stats")
    RESOLVE(capture_epoch, "ptj_capture_epoch")
    RESOLVE(advance_capture_epoch, "ptj_advance_capture_epoch")
#undef RESOLVE
    if (!api.start || !api.session_id || !api.submit || !api.stats || !api.stop || !api.destroy ||
         !api.stock || !api.eye || !api.submit_stream || !api.stream_stats || !api.capture_epoch ||
         !api.advance_capture_epoch) {
        set_error(-2, "video C ABI exports missing"); dlclose(video_library); video_library = nullptr; return false;
    }
    return true;
}
void stop_video(const char* stopped_state = "stopped") {
    state = "stopping";
    if (set_stock_sink) set_stock_sink(nullptr, nullptr); // Drains old callback on control thread.
    if (set_eye_sink) set_eye_sink(nullptr, nullptr);
    stock_sink_registered = false;
    stock_input_identity_supported = false;
    bridge().detach_and_drain();
    if (video) {
        api.stop(video);
        for (uint32_t i = 0; i < PTJ_STREAMS; ++i) api.stream_stats(video, i, &stream_stats[i]);
        video_stats = stream_stats[PTJ_MOUTH];
        api.destroy(video); video = nullptr;
    }
    // Keep the video DSO and disabled hook resident. Never dlclose from a callback.
    state = stopped_state;
}
bool bind_main_payload_sinks() {
    if (!video || stock_sink_registered) return false;
    void* main_payload = dlopen("libpicoet_hook.so", RTLD_NOW | RTLD_NOLOAD);
    if (!main_payload) return false;
    set_stock_sink = reinterpret_cast<decltype(set_stock_sink)>(dlsym(main_payload, "picoet_set_stock_sink"));
    set_eye_sink = reinterpret_cast<decltype(set_eye_sink)>(dlsym(main_payload, "picoet_set_eye_sink"));
    auto identity_version = reinterpret_cast<uint32_t (*)()>(dlsym(main_payload, "picoet_stock_input_identity_version"));
    stock_input_identity_supported = identity_version && identity_version() == 1;
    dlclose(main_payload); // The installed main payload remains resident.
    bridge().set_audited(hook_status == 1 && stock_input_identity_supported);
    if (set_stock_sink) {
        set_stock_sink(stock_callback, nullptr);
        stock_sink_registered = true;
    }
    if (set_eye_sink) set_eye_sink(eye_callback, video);
    return stock_sink_registered;
}
void start_video() {
    if (video) { set_error(-3, "already started; stop before creating another owner"); return; }
    state = "starting";
    if (!install() || !load_video()) { state = "error"; return; }
    PTJConfig config{}; config.struct_bytes = sizeof(config);
    int rc = api.start(&config, &video);
    if (rc) { set_error(-2, "ptj_start rc=%d", rc); state = "error"; return; }
    video_stats = {};
    for (auto& stream : stream_stats) stream = {};
    ++starts;
    // Existing main payload owns inference; no second inference/camera tool.
    bridge().arm(video, api.session_id(video), api.submit, api.stock, start_ticks,
                 false, api.submit_stream, api.capture_epoch, api.advance_capture_epoch);
    if (!bind_main_payload_sinks())
        log("stock labels unavailable: main payload not loaded or has no stock sink");
    state = "armed";
}
bool commands() {
    char path[1024], line[256]{};
    snprintf(path, sizeof(path), "%s/camera-control.txt", root);
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    ssize_t n = read(fd, line, sizeof(line) - 1); close(fd);
    if (n <= 0 || line[n - 1] != '\n' || !strcmp(line, last_command)) return false;
    strcpy(last_command, line);
    uint64_t id = 0;
    CameraCommand command{};
    int parsed = parse_camera_control(line, owner_id, command_id, id, command);
    if (parsed == 1) return false;
    if (parsed == -3) { ++rejected_owner; set_error(-2, "control owner mismatch"); return true; }
    if (parsed) { set_error(-2, "control needs: owner_hex command_id start|stop"); return true; }
    command_id = id; command_result = 0; error[0] = 0;
    if (command == CameraCommand::Start) start_video();
    else stop_video();
    return true;
}
bool any_stream_subscribed() {
    if (!video) return false;
    for (uint32_t i = 0; i < PTJ_STREAMS; ++i) {
        PTJStats s{};
        api.stream_stats(video, i, &s);
        if (s.connected) return true;
    }
    return false;
}
void wait_idle_control(int inotify_fd, int timeout_ms) {
    if (inotify_fd < 0) { usleep(static_cast<useconds_t>(timeout_ms) * 1000u); return; }
    const uint64_t deadline = now_ns() + uint64_t(timeout_ms) * 1000000ULL;
    for (;;) {
        const uint64_t now = now_ns();
        if (now >= deadline) return;
        const int remain = int((deadline - now + 999999ULL) / 1000000ULL);
        pollfd pfd{inotify_fd, POLLIN, 0};
        const int rc = poll(&pfd, 1, remain);
        if (rc == 0) return;
        if (rc < 0) {
            if (errno == EINTR) continue;
            usleep(100000);
            return;
        }
        bool woke = false;
        alignas(inotify_event) char buf[1024];
        for (;;) {
            const ssize_t n = read(inotify_fd, buf, sizeof(buf));
            if (n <= 0) break;
            ssize_t off = 0;
            while (off + ssize_t(sizeof(inotify_event)) <= n) {
                const auto* ev = reinterpret_cast<const inotify_event*>(buf + off);
                if ((ev->mask & IN_Q_OVERFLOW) || (ev->len > 0 && !strcmp(ev->name, "camera-control.txt")))
                    woke = true;
                off += ssize_t(sizeof(inotify_event)) + ssize_t(ev->len);
            }
        }
        if (woke) return;
    }
}
void* control(void*) {
    pthread_setname_np(pthread_self(), "camera-jpeg-ctl");
    bridge(); // Construct the callback gate here, not in a competing global initializer.
    start_ticks = process_start_ticks();
    owner_id = now_ns() ^ (uint64_t(getpid()) << 32) ^ start_ticks;
    if (!start_ticks) { set_error(-1, "cannot bind process start_ticks"); state = "error"; }
    int inotify_fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
    if (inotify_fd >= 0 && inotify_add_watch(inotify_fd, root, IN_MOVED_TO | IN_CLOSE_WRITE | IN_CREATE) < 0) {
        close(inotify_fd);
        inotify_fd = -1;
    }
    bool published = false, prev_subscribed = false;
    uint64_t last_status_ns = 0;
    for (;;) {
        bool dirty = !published;
        if (start_ticks && commands()) dirty = true;
        if (video && !stock_sink_registered && bind_main_payload_sinks()) {
            log("stock labels sink bound after main payload load");
            dirty = true;
        }
        if (video && bridge().identity_fault()) {
            stop_video("identity_fault");
            set_error(-4, "camera identity/sensor regressed; explicit start required for new owner");
            dirty = true;
        }
        const bool subscribed = any_stream_subscribed();
        const uint64_t now = now_ns();
        const uint64_t interval = subscribed ? 100000000ULL : 30000000000ULL;
        if (dirty || subscribed != prev_subscribed || now - last_status_ns >= interval) {
            status();
            published = true;
            last_status_ns = now;
        }
        prev_subscribed = subscribed;
        if (subscribed) usleep(100000);
        else wait_idle_control(inotify_fd, 2000);
    }
    return nullptr;
}
__attribute__((constructor)) void initialize() {
    Dl_info info{};
    if (!dladdr(reinterpret_cast<const void*>(initialize), &info) || !info.dli_fname ||
        strlen(info.dli_fname) >= sizeof(root)) { log("cannot locate payload directory"); return; }
    strcpy(root, info.dli_fname);
    char* slash = strrchr(root, '/');
    if (!slash) { log("absolute payload path required"); return; }
    *slash = 0;
    pthread_t thread;
    int rc = pthread_create(&thread, nullptr, control, nullptr);
    if (!rc) pthread_detach(thread);
    else log("idle control thread creation failed rc=%d", rc);
}
} // namespace
