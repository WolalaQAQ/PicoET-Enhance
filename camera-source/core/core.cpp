#include "ptj_source.h"
#include "borrow_api.h"
#include "../stock_record.h"
#include "../capture_context.h"
#include <cerrno>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <setjmp.h>
#include <sstream>
#include <thread>
#include <vector>
#include <jpeglib.h>
#if defined(_WIN32)
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
using Socket = SOCKET;
using PollFD = WSAPOLLFD;
static constexpr Socket bad_socket = INVALID_SOCKET;
static int socket_error() { return WSAGetLastError(); }
static bool would_block(int e) { return e == WSAEWOULDBLOCK; }
static void close_socket(Socket s) { closesocket(s); }
static void nonblocking(Socket s) { u_long one = 1; ioctlsocket(s, FIONBIO, &one); }
static int poll_sockets(PollFD* p, unsigned n, int ms) { return WSAPoll(p, n, ms); }
static int socket_outq_bytes(Socket) { return -1; }
static uint64_t mono_ns() {
    LARGE_INTEGER now, freq; QueryPerformanceCounter(&now); QueryPerformanceFrequency(&freq);
    return uint64_t(now.QuadPart / freq.QuadPart) * 1000000000ULL +
           uint64_t(now.QuadPart % freq.QuadPart) * 1000000000ULL / uint64_t(freq.QuadPart);
}
static uint64_t process_id() { return GetCurrentProcessId(); }
#else
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
using Socket = int;
using PollFD = pollfd;
static constexpr Socket bad_socket = -1;
static int socket_error() { return errno; }
static bool would_block(int e) { return e == EAGAIN || e == EWOULDBLOCK || e == EINTR; }
static void close_socket(Socket s) { close(s); }
static void nonblocking(Socket s) { fcntl(s, F_SETFL, fcntl(s, F_GETFL, 0) | O_NONBLOCK); }
static int poll_sockets(PollFD* p, unsigned n, int ms) { return poll(p, n, ms); }
static int socket_outq_bytes(Socket s) {
#if defined(TIOCOUTQ)
    int queued = 0;
    return ioctl(s, TIOCOUTQ, &queued) == 0 && queued >= 0 ? queued : -1;
#else
    (void)s;
    return -1;
#endif
}
static uint64_t mono_ns() {
    timespec t{}; clock_gettime(CLOCK_MONOTONIC, &t);
    return uint64_t(t.tv_sec) * 1000000000ULL + uint64_t(t.tv_nsec);
}
static uint64_t process_id() { return uint64_t(getpid()); }
#endif

static void atomic_max(std::atomic<uint64_t>& value, uint64_t n) {
    uint64_t old = value.load(std::memory_order_relaxed);
    while (old < n && !value.compare_exchange_weak(old, n, std::memory_order_relaxed)) {}
}
struct Counters {
#define PTJ_ATOMIC(n) std::atomic<uint64_t> n{0};
    PTJ_COUNTER_FIELDS(PTJ_ATOMIC)
#undef PTJ_ATOMIC
};
struct EncodedFrame {
    PTJHeader header{};
    std::vector<uint8_t> jpeg;
};
struct Client {
    Socket fd;
    bool pair;
    bool mjpeg = false;
    bool has_after_seq = false;
    uint64_t after_seq = 0;
    std::atomic<bool> closed{false}, done{false};
    std::mutex mutex;
    std::condition_variable changed;
    std::shared_ptr<const EncodedFrame> pending;
    std::thread writer;
    explicit Client(Socket s, bool p, bool http = false) : fd(s), pair(p), mjpeg(http) {}
    ~Client() { close_socket(fd); }
};
struct Frame {
    std::array<uint8_t, PTJ_PIXELS> copy_pixels{}; // Compatibility submit only, never the daemon input.
    const uint8_t* pixels = nullptr;
    bool borrowed = false;
    PTJMeta meta{};
    uint64_t copy_ns = 0, subscription = 0;
    std::shared_ptr<Client> client;
};
struct ResultPacket {
    size_t size;
    std::array<uint8_t, sizeof(PTJStockRecord)> bytes;
};
struct PTJSource {
    uint64_t session;
    uint64_t service_generation = 0; // Root-verified immutable owner; never inferred from labels.
    uint32_t timeout_ms;
    Socket listener = bad_socket;
    Socket discovery = bad_socket;
#if !defined(_WIN32)
    int wakeup[2]{-1, -1};
#endif
    std::atomic<bool> running{true};
    mutable std::mutex mutex;
    std::mutex stop_mutex;
    std::condition_variable changed;
    std::array<Frame, 2> frames;
    int pending = -1, processing = -1;
    bool has_seq = false;
    uint64_t last_seen_seq = 0;
    std::shared_ptr<Client> client;
    std::vector<std::shared_ptr<Client>> jpeg_clients;
    uint64_t image_generation = 0;
    std::array<uint16_t, 3> camera_ports{};
    uint32_t stream_id = 0;
    Counters stats;
    bool results_allowed = true;
    std::shared_ptr<Client> stock_client;
    std::vector<std::shared_ptr<Client>> retired_stock_clients;
    std::condition_variable stock_changed;
    std::array<ResultPacket, 16> stock_records;
    size_t stock_head = 0, stock_size = 0;
    uint64_t stock_connection = 0;
    CoreBorrowStats borrow;
    std::thread server, worker;
#if defined(_WIN32)
    bool winsock = false;
#endif
};

#if defined(PTJ_CORE_TEST)
static CoreTestHook test_hook = nullptr;
static void* test_context = nullptr;
extern "C" void core_test_set_hook(CoreTestHook hook, void* context) {
    // Tests set once before creating threads and clear only after join.
    test_hook = hook; test_context = context;
}
static void test_checkpoint(uint32_t stage, const uint8_t* p) {
    if (test_hook) test_hook(stage, p, test_context);
}
#else
static inline void test_checkpoint(uint32_t, const uint8_t*) {}
#endif
/* Bytes are only read under exclusive Processing ownership. IEEE CRC32. */
static uint32_t raw_crc32(const uint8_t* p) {
    test_checkpoint(2, p);
    static const std::array<uint32_t, 256> table = [] {
        std::array<uint32_t, 256> t{};
        for (uint32_t i = 0; i < 256; ++i) {
            uint32_t n = i;
            for (int k = 0; k < 8; ++k) n = (n >> 1) ^ ((n & 1) ? 0xedb88320U : 0);
            t[i] = n;
        }
        return t;
    }();
    uint32_t crc = 0xffffffffU;
    for (size_t i = 0; i < PTJ_PIXELS; ++i) crc = table[(crc ^ p[i]) & 255] ^ (crc >> 8);
    return crc ^ 0xffffffffU;
}

enum class IOResult { Ok, Error, Timeout, Stopped };
static IOResult write_all(PTJSource& s, Socket fd, const void* bytes, size_t count,
                          uint64_t deadline) {
    const auto* p = static_cast<const char*>(bytes);
    while (count) {
        if (!s.running.load(std::memory_order_relaxed)) return IOResult::Stopped;
        const uint64_t now = mono_ns();
        if (now >= deadline) return IOResult::Timeout;
#if defined(_WIN32)
        int n = send(fd, p, int(count), 0);
#else
        ssize_t n = send(fd, p, count, MSG_NOSIGNAL);
#endif
        if (n > 0) { p += n; count -= size_t(n); continue; }
        if (n == 0 || !would_block(socket_error())) return IOResult::Error;
        PollFD pollfd{fd, POLLOUT, 0};
        int ms = int(std::min<uint64_t>(10, (deadline - now + 999999) / 1000000));
        int rc = poll_sockets(&pollfd, 1, ms);
        if (rc < 0) {
            if (would_block(socket_error())) continue;
            return IOResult::Error;
        }
        if (pollfd.revents & (POLLERR | POLLHUP | POLLNVAL)) return IOResult::Error;
    }
    return IOResult::Ok;
}
static void finish_frame(PTJSource& s, Frame& f) { // mutex held; every pixel reader has finished
    if (f.borrowed) {
        ++s.borrow.completions; --s.borrow.active;
        s.borrow.last_completed_address = uint64_t(reinterpret_cast<uintptr_t>(f.pixels));
        s.borrow.last_completed_seq = f.meta.source_seq;
    }
    f.pixels = nullptr; f.borrowed = false; f.client.reset();
}
static void clear_pending(PTJSource& s, bool stop) { // mutex held
    if (s.pending < 0) return;
    finish_frame(s, s.frames[size_t(s.pending)]);
    s.pending = -1;
    if (stop) ++s.stats.cancel_stop; else ++s.stats.cancel_disconnect;
}
static void drop_client(PTJSource& s, const std::shared_ptr<Client>& client) {
    std::lock_guard<std::mutex> lock(s.mutex);
    if (s.client != client) return;
    s.client.reset();
    clear_pending(s, false);
}
static PTJHeader header_for(const PTJSource& s, const Frame& f, uint32_t crc) {
    PTJHeader h{};
    std::memcpy(h.magic, "PTJ1", 4); h.version = 1; h.header_bytes = 128;
    h.session_id = s.session; h.source_seq = f.meta.source_seq;
    h.sensor_ns = f.meta.sensor_ns; h.vendor_ns = f.meta.vendor_ns;
    h.copy_mono_ns = f.copy_ns;
    h.eye0_sensor_ns = f.meta.eye0_sensor_ns; h.eye1_sensor_ns = f.meta.eye1_sensor_ns;
    h.mouth_sensor_ns = f.meta.mouth_sensor_ns; h.raw_identity = f.meta.raw_identity;
    h.width = PTJ_WIDTH; h.height = PTJ_HEIGHT; h.raw_crc32 = crc; h.quality = 95;
    return h;
}
static IOResult emit(PTJSource& s, Socket fd, PTJHeader& h, const void* p,
                      uint32_t count, uint64_t deadline, bool terminal = false) {
    h.payload_bytes = count; h.emit_mono_ns = mono_ns();
    if (!terminal && (h.flags & PTJ_RAW)) test_checkpoint(4, static_cast<const uint8_t*>(p));
    IOResult result;
    if (terminal) {
        // stop has already cleared running. One nonblocking best-effort END only.
#if defined(_WIN32)
        int n = send(fd, reinterpret_cast<const char*>(&h), sizeof(h), 0);
#else
        ssize_t n = send(fd, &h, sizeof(h), MSG_NOSIGNAL);
#endif
        return n == sizeof(h) ? IOResult::Ok : IOResult::Error;
    }
    result = write_all(s, fd, &h, sizeof(h), deadline);
    if (result == IOResult::Ok && count) result = write_all(s, fd, p, count, deadline);
    if (result == IOResult::Ok) {
        ++s.stats.sent_packets; s.stats.sent_payload_bytes += count;
    }
    return result;
}
static void cancel_jpeg_client(Client& client) {
    { std::lock_guard<std::mutex> lock(client.mutex); client.closed = true; }
#if defined(_WIN32)
    shutdown(client.fd, SD_BOTH);
#else
    shutdown(client.fd, SHUT_RDWR);
#endif
    client.changed.notify_all();
}
static bool socket_dead_nonblocking(Socket fd) {
    PollFD pfd{fd, 0, 0};
    const int rc = poll_sockets(&pfd, 1, 0);
    if (rc < 0) return socket_error() != EINTR;
    return rc > 0 && (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0;
}
static void jpeg_writer(PTJSource& s, Client& client) {
    // When running with production timeouts (>200 ms), gate writes on kernel TIOCOUTQ so
    // Wi-Fi jitter drops stale intermediate frames instead of stuffing SO_SNDBUF and kicking.
    static constexpr int jpeg_outq_limit = 65536;
    uint64_t congested_since = 0;
    while (s.running && !client.closed) {
        std::shared_ptr<const EncodedFrame> frame;
        {
            std::unique_lock<std::mutex> lock(client.mutex);
            if (congested_since) {
                client.changed.wait_for(lock, std::chrono::milliseconds(10), [&] {
                    return !s.running || client.closed;
                });
            } else {
                client.changed.wait(lock, [&] {
                    return client.pending || !s.running || client.closed;
                });
            }
            if (!s.running || client.closed) break;
            if (s.timeout_ms > 200) {
                const int queued = socket_outq_bytes(client.fd);
                if (queued >= jpeg_outq_limit) {
                    const uint64_t now = mono_ns();
                    if (!congested_since) congested_since = now;
                    if (socket_dead_nonblocking(client.fd)) {
                        ++s.stats.send_errors;
                        lock.unlock();
                        cancel_jpeg_client(client);
                        break;
                    }
                    if (now - congested_since >= uint64_t(s.timeout_ms) * 1000000ULL) {
                        ++s.stats.send_errors;
                        ++s.stats.send_timeouts;
                        lock.unlock();
                        cancel_jpeg_client(client);
                        break;
                    }
                    continue;
                }
                congested_since = 0;
            }
            if (!client.pending) continue;
            frame = std::move(client.pending);
        }
        const uint64_t deadline = mono_ns() + uint64_t(s.timeout_ms) * 1000000ULL;
        IOResult result;
        if (client.mjpeg) {
            std::ostringstream part;
            part << "--pico-camera\r\nContent-Type: image/jpeg\r\nContent-Length: " << frame->jpeg.size()
                 << "\r\nX-Session-ID: " << frame->header.session_id
                 << "\r\nX-Source-Sequence: " << frame->header.source_seq
                 << "\r\nX-Sensor-Nanoseconds: " << frame->header.sensor_ns << "\r\n\r\n";
            const std::string prefix = part.str();
            result = write_all(s, client.fd, prefix.data(), prefix.size(), deadline);
            if (result == IOResult::Ok)
                result = write_all(s, client.fd, frame->jpeg.data(), frame->jpeg.size(), deadline);
            if (result == IOResult::Ok) result = write_all(s, client.fd, "\r\n", 2, deadline);
            if (result == IOResult::Ok) {
                ++s.stats.sent_packets; s.stats.sent_payload_bytes += frame->jpeg.size();
            }
        } else {
            PTJHeader header = frame->header;
            result = emit(s, client.fd, header, frame->jpeg.data(), uint32_t(frame->jpeg.size()), deadline);
        }
        if (result != IOResult::Ok) {
            ++s.stats.send_errors;
            if (result == IOResult::Timeout) ++s.stats.send_timeouts;
            cancel_jpeg_client(client);
            break;
        }
        ++s.stats.sent_sources; atomic_max(s.stats.last_sent_seq, frame->header.source_seq);
    }
    // Only a complete frame may be followed by END. A partial write closes instead.
    if (!s.running && !client.closed && !client.mjpeg) {
        PTJHeader header{};
        std::memcpy(header.magic, "PTJ1", 4);
        header.version = 1; header.header_bytes = sizeof(header); header.flags = PTJ_END;
        header.session_id = s.session; header.width = PTJ_WIDTH; header.height = PTJ_HEIGHT; header.quality = 95;
        emit(s, client.fd, header, nullptr, 0, 0, true);
    }
    { std::lock_guard<std::mutex> lock(client.mutex); client.pending.reset(); }
    client.done = true;
}
static void reap_jpeg_clients(PTJSource& s) {
    std::vector<std::shared_ptr<Client>> clients;
    { std::lock_guard<std::mutex> lock(s.mutex); clients = s.jpeg_clients; }
    for (const auto& client : clients) {
        char byte;
        const int n = recv(client->fd, &byte, 1, MSG_PEEK);
        if (n == 0 || n > 0 || (n < 0 && !would_block(socket_error()))) cancel_jpeg_client(*client);
        if (!client->done) continue;
        client->writer.join();
        std::lock_guard<std::mutex> lock(s.mutex);
        s.jpeg_clients.erase(std::remove(s.jpeg_clients.begin(), s.jpeg_clients.end(), client), s.jpeg_clients.end());
        if (s.jpeg_clients.empty() && !s.client) clear_pending(s, false);
    }
}
struct JPEGError {
    jpeg_error_mgr base;
    jmp_buf jump;
};
static void jpeg_failure(j_common_ptr c) {
    auto* error = reinterpret_cast<JPEGError*>(c->err);
    longjmp(error->jump, 1);
}
#if defined(_MSC_VER)
#pragma warning(push)
// The setjmp scopes below contain POD locals only; no C++ destructor is bypassed.
#pragma warning(disable: 4611)
#endif
class Encoder {
    jpeg_compress_struct jpeg{};
    JPEGError error{};
    bool ready = false;
public:
    unsigned char* data = nullptr;
    unsigned long size = 0;
    Encoder() {
        jpeg.err = jpeg_std_error(&error.base); error.base.error_exit = jpeg_failure;
        // No C++ automatic objects live across this libjpeg error jump.
        if (setjmp(error.jump)) return;
        jpeg_create_compress(&jpeg);
        ready = true;
    }
    ~Encoder() { jpeg_destroy_compress(&jpeg); std::free(data); }
    bool encode(const uint8_t* pixels) {
        test_checkpoint(3, pixels);
        if (!ready) return false;
        if (setjmp(error.jump)) { jpeg_abort_compress(&jpeg); return false; }
        std::free(data); data = nullptr; size = 0;
        jpeg_mem_dest(&jpeg, &data, &size);
        jpeg.image_width = PTJ_WIDTH; jpeg.image_height = PTJ_HEIGHT;
        jpeg.input_components = 1; jpeg.in_color_space = JCS_GRAYSCALE;
        jpeg_set_defaults(&jpeg); jpeg_set_quality(&jpeg, 95, TRUE);
        jpeg_start_compress(&jpeg, TRUE);
        while (jpeg.next_scanline < PTJ_HEIGHT) {
            JSAMPROW row = const_cast<JSAMPROW>(pixels + jpeg.next_scanline * PTJ_WIDTH);
            jpeg_write_scanlines(&jpeg, &row, 1);
        }
        jpeg_finish_compress(&jpeg);
        return true;
    }
};
#if defined(_MSC_VER)
#pragma warning(pop)
#endif
static void encode_loop(PTJSource& s) {
    Encoder encoder;
    while (true) {
        int slot;
        {
            std::unique_lock<std::mutex> lock(s.mutex);
            s.changed.wait(lock, [&] { return !s.running || s.pending >= 0; });
            if (!s.running) break;
            slot = s.pending; s.pending = -1; s.processing = slot;
        }
        Frame& f = s.frames[size_t(slot)];
        const auto client = f.client;
        test_checkpoint(1, f.pixels);
        PTJHeader h = header_for(s, f, raw_crc32(f.pixels));
        h.encode_begin_ns = mono_ns();
        const bool encoded = encoder.encode(f.pixels);
        h.encode_end_ns = mono_ns();
        uint64_t elapsed = h.encode_end_ns - h.encode_begin_ns;
        s.stats.encode_total_ns += elapsed; atomic_max(s.stats.encode_max_ns, elapsed);
        IOResult result = IOResult::Error;
        bool still_subscribed;
        { std::lock_guard<std::mutex> lock(s.mutex);
          still_subscribed = client ? s.client == client :
              !s.jpeg_clients.empty() && f.subscription == s.image_generation; }
        if (!encoded) ++s.stats.encode_errors;
        else {
            ++s.stats.encoded;
            if (!s.running) { ++s.stats.cancel_stop; }
            else if (!still_subscribed) { ++s.stats.cancel_disconnect; }
            else if (!client) {
                auto packet = std::make_shared<EncodedFrame>();
                packet->header = h; packet->header.flags = PTJ_JPEG | (f.meta.flags & PTJ_REPLAY);
                packet->header.payload_bytes = uint32_t(encoder.size);
                packet->jpeg.assign(encoder.data, encoder.data + encoder.size);
                std::vector<std::shared_ptr<Client>> clients;
                { std::lock_guard<std::mutex> lock(s.mutex); clients = s.jpeg_clients; }
                for (const auto& receiver : clients) {
                    if (receiver->closed) continue;
                    {
                        std::lock_guard<std::mutex> lock(receiver->mutex);
                        if (receiver->closed ||
                            (receiver->has_after_seq && f.meta.source_seq <= receiver->after_seq))
                            continue;
                        receiver->pending = packet;
                    }
                    receiver->changed.notify_one();
                }
            } else {
                const uint64_t deadline = mono_ns() + uint64_t(s.timeout_ms) * 1000000ULL;
                if (client->pair) {
                    PTJHeader raw = h;
                    raw.flags = PTJ_RAW | (f.meta.flags & PTJ_REPLAY);
                    // Direct-memory reference has no encoding stage.
                    raw.encode_begin_ns = raw.encode_end_ns = 0;
                    result = emit(s, client->fd, raw, f.pixels, PTJ_PIXELS, deadline);
                } else result = IOResult::Ok;
                if (result == IOResult::Ok) {
                    h.flags = PTJ_JPEG | (f.meta.flags & PTJ_REPLAY);
                    result = emit(s, client->fd, h, encoder.data, uint32_t(encoder.size), deadline);
                }
                if (result == IOResult::Ok) {
                    ++s.stats.sent_sources; s.stats.last_sent_seq = h.source_seq;
                } else if (result == IOResult::Stopped) {
                    ++s.stats.cancel_stop; drop_client(s, client);
                }
                else {
                    ++s.stats.send_errors;
                    if (result == IOResult::Timeout) ++s.stats.send_timeouts;
                    drop_client(s, client);
                }
            }
        }
        test_checkpoint(5, f.pixels);
        {
            std::lock_guard<std::mutex> lock(s.mutex);
            finish_frame(s, f); s.processing = -1;
        }
    }
}

static void cancel_stock_client_locked(PTJSource& s, const std::shared_ptr<Client>& client) {
    if (!client) return;
    client->closed = true;
#if defined(_WIN32)
    shutdown(client->fd, SD_BOTH);
#else
    shutdown(client->fd, SHUT_RDWR);
#endif
    if (s.stock_client == client) {
        s.retired_stock_clients.push_back(std::move(s.stock_client));
        s.stock_size = 0;
    }
}
static void stock_writer(PTJSource& s, Client& client) {
    static constexpr int stock_outq_limit = 32768;
    uint64_t congested_since = 0;
    while (s.running && !client.closed) {
        ResultPacket record{};
        bool have_record = false;
        {
            std::unique_lock<std::mutex> lock(s.mutex);
            s.stock_changed.wait(lock, [&] {
                return !s.running || client.closed ||
                       (s.stock_client.get() == &client && s.stock_size > 0);
            });
            if (!s.running || client.closed || s.stock_client.get() != &client) break;
            if (s.timeout_ms > 200) {
                const int queued = socket_outq_bytes(client.fd);
                if (queued >= stock_outq_limit) {
                    const uint64_t now = mono_ns();
                    if (!congested_since) congested_since = now;
                    // Keep only the freshest result record while congested.
                    if (s.stock_size > 1) {
                        s.stock_head = (s.stock_head + s.stock_size - 1) % s.stock_records.size();
                        s.stock_size = 1;
                    }
                    if (socket_dead_nonblocking(client.fd)) {
                        ++s.stats.send_errors;
                        cancel_stock_client_locked(s, s.stock_client);
                        break;
                    }
                    if (now - congested_since >= uint64_t(s.timeout_ms) * 1000000ULL) {
                        ++s.stats.send_errors;
                        ++s.stats.send_timeouts;
                        cancel_stock_client_locked(s, s.stock_client);
                        break;
                    }
                    s.stock_changed.wait_for(lock, std::chrono::milliseconds(10), [&] {
                        return !s.running || client.closed || s.stock_client.get() != &client;
                    });
                    continue;
                }
                congested_since = 0;
            }
            if (s.stock_size > 0) {
                record = s.stock_records[s.stock_head];
                s.stock_head = (s.stock_head + 1) % s.stock_records.size();
                --s.stock_size;
                have_record = true;
            }
        }
        if (!have_record) continue;
        const uint64_t deadline = mono_ns() + uint64_t(s.timeout_ms) * 1000000ULL;
        const IOResult result = write_all(s, client.fd, record.bytes.data(), record.size, deadline);
        if (result != IOResult::Ok) {
            ++s.stats.send_errors;
            if (result == IOResult::Timeout) ++s.stats.send_timeouts;
            std::lock_guard<std::mutex> lock(s.mutex);
            if (s.stock_client.get() == &client) cancel_stock_client_locked(s, s.stock_client);
            else client.closed = true;
            break;
        }
    }
    client.done = true;
}
static void reap_stock_clients(PTJSource& s) {
    std::shared_ptr<Client> active;
    {
        std::lock_guard<std::mutex> lock(s.mutex);
        active = s.stock_client;
    }
    if (active) {
        char byte;
        const int n = recv(active->fd, &byte, 1, MSG_PEEK);
        if (n == 0 || n > 0 || (n < 0 && !would_block(socket_error()))) {
            {
                std::lock_guard<std::mutex> lock(s.mutex);
                cancel_stock_client_locked(s, active);
            }
            s.stock_changed.notify_all();
        }
    }
    std::vector<std::shared_ptr<Client>> to_join;
    {
        std::lock_guard<std::mutex> lock(s.mutex);
        auto it = s.retired_stock_clients.begin();
        while (it != s.retired_stock_clients.end()) {
            if ((*it)->done) {
                to_join.push_back(std::move(*it));
                it = s.retired_stock_clients.erase(it);
            } else {
                ++it;
            }
        }
    }
    for (auto& c : to_join) {
        if (c->writer.joinable()) c->writer.join();
    }
}
static std::string camera_catalog(PTJSource& s) {
    std::lock_guard<std::mutex> lock(s.mutex);
    if (!s.service_generation || !s.camera_ports[0]) return {};
    static const char* names[] = {"mouth", "eye_left", "eye_right"};
    static const unsigned lanes[] = {2, 0, 1};
    std::ostringstream json;
    json << "{\"service\":\"pico-camera\",\"version\":1,\"session_id\":\"" << s.session
         << "\",\"service_generation\":\"" << s.service_generation
         << "\",\"timestamp_semantics\":\"camera5_parent_sensor_ns\",\"independent_eye_exposures\":false"
            ",\"protocols\":[\"ptj1\",\"http-mjpeg\"],\"max_clients_per_stream\":8,\"streams\":[";
    for (size_t i = 0; i < s.camera_ports.size(); ++i) {
        if (i) json << ',';
        json << "{\"id\":\"" << names[i] << "\",\"source_lane\":" << lanes[i]
             << ",\"port\":" << s.camera_ports[i]
             << ",\"path\":\"/stream.mjpg\",\"width\":400,\"height\":400,\"pixel_format\":\"gray8\""
                ",\"encoding\":\"jpeg\",\"quality\":95}";
    }
    json << "]}";
    return json.str();
}
static bool http_response(PTJSource& s, Socket fd, const char* code, const char* type, const std::string& body) {
    std::ostringstream text;
    text << "HTTP/1.1 " << code << "\r\nContent-Type: " << type
         << "\r\nContent-Length: " << body.size() << "\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n" << body;
    const std::string response = text.str();
    return write_all(s, fd, response.data(), response.size(), mono_ns() + 100000000ULL) == IOResult::Ok;
}
static void probe_and_reap_image_clients(PTJSource& s) {
    std::shared_ptr<Client> current;
    bool check_jpeg = false;
    {
        std::lock_guard<std::mutex> lock(s.mutex);
        current = s.client;
        check_jpeg = !s.jpeg_clients.empty();
    }
    if (current) {
        char c;
        const int n = recv(current->fd, &c, 1, MSG_PEEK);
        if (n == 0 || n > 0 || (n < 0 && !would_block(socket_error()))) drop_client(s, current);
    }
    if (!check_jpeg) return;
    reap_jpeg_clients(s);
    // If any JPEG client was just marked closed by MSG_PEEK above, give its writer a few ms to exit before rejecting.
    const uint64_t deadline = mono_ns() + 10000000ULL;
    for (;;) {
        bool any_closing = false;
        {
            std::lock_guard<std::mutex> lock(s.mutex);
            for (const auto& client : s.jpeg_clients) {
                if (client->closed) { any_closing = true; break; }
            }
        }
        if (!any_closing || mono_ns() >= deadline) break;
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
        reap_jpeg_clients(s);
    }
}
static void subscribe_jpeg(PTJSource& s, Socket fd, bool http) {
    {
        bool need_reap = false;
        {
            std::lock_guard<std::mutex> lock(s.mutex);
            need_reap = s.client != nullptr || s.jpeg_clients.size() >= 8;
        }
        if (need_reap) probe_and_reap_image_clients(s);
    }
    auto client = std::make_shared<Client>(fd, false, http);
    if (http) {
        bool available;
        { std::lock_guard<std::mutex> lock(s.mutex);
          available = s.running && !s.client && s.jpeg_clients.size() < 8; }
        if (!available) {
            http_response(s, fd, "503 Service Unavailable", "text/plain", "Camera subscriber limit reached\n");
            return;
        }
        static const char response[] =
            "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=pico-camera\r\n"
            "Cache-Control: no-store\r\nConnection: close\r\n\r\n";
        if (write_all(s, fd, response, sizeof(response)-1, mono_ns()+100000000ULL) != IOResult::Ok) return;
    }
    std::lock_guard<std::mutex> lock(s.mutex);
    if (!s.running || s.client || s.jpeg_clients.size() >= 8) return;
    if (s.jpeg_clients.empty()) { ++s.image_generation; s.has_seq = false; }
    client->has_after_seq = s.has_seq;
    client->after_seq = s.has_seq ? s.last_seen_seq : 0;
    s.jpeg_clients.push_back(client);
    ++s.stats.connections;
    try { client->writer = std::thread(jpeg_writer, std::ref(s), std::ref(*client)); }
    catch (...) { s.jpeg_clients.pop_back(); }
}
static void answer_discovery(PTJSource& s) {
    static constexpr char request[] = "PICO_MOUTH_DISCOVER_V1\n";
    static constexpr char cameras[] = "PICO_CAMERA_DISCOVER_V1\n";
    char bytes[64]{};
    sockaddr_in peer{};
#if defined(_WIN32)
    int peer_bytes = sizeof(peer);
#else
    socklen_t peer_bytes = sizeof(peer);
#endif
    const int received = int(recvfrom(s.discovery, bytes, sizeof(bytes), 0,
                                     reinterpret_cast<sockaddr*>(&peer), &peer_bytes));
    if (received == int(sizeof(cameras)-1) && !std::memcmp(bytes, cameras, sizeof(cameras)-1)) {
        const std::string catalog = camera_catalog(s);
        if (!catalog.empty())
            sendto(s.discovery, catalog.data(), int(catalog.size()), 0,
                   reinterpret_cast<const sockaddr*>(&peer), peer_bytes);
        return;
    }
    if (s.stream_id || received != int(sizeof(request)-1) || std::memcmp(bytes, request, sizeof(request)-1)) return;
    PTJCaptureContext context;
    {
        std::lock_guard<std::mutex> lock(s.mutex);
        if (!s.running || !s.service_generation) return;
        context.capture_session_id = s.session;
        context.service_generation = s.service_generation;
    }
    sendto(s.discovery, reinterpret_cast<const char*>(&context), sizeof(context), 0,
           reinterpret_cast<const sockaddr*>(&peer), peer_bytes);
}
struct PendingClient {
    Socket fd = bad_socket;
    uint64_t deadline = 0;
    uint64_t command_received = 0;
    char command[256]{};
    size_t command_used = 0;
    bool reading_headers = false;
    unsigned header_bytes = 0;
    unsigned header_newlines = 1;
};
enum class PendingState { Keep, Drop, Dispatched };
static void dispatch_http_command(PTJSource& s, Socket fd, const char* command) {
    if (!std::strncmp(command, "GET /stream.mjpg HTTP/1.", sizeof("GET /stream.mjpg HTTP/1.")-1)) {
        subscribe_jpeg(s, fd, true);
    } else if (!std::strncmp(command, "GET /cameras HTTP/1.", 20) ||
               !std::strncmp(command, "GET / HTTP/1.", 13)) {
        const std::string catalog = camera_catalog(s);
        http_response(s, fd, catalog.empty() ? "503 Service Unavailable" : "200 OK",
                      "application/json", catalog.empty() ? "{\"error\":\"camera source not attached\"}" : catalog);
        close_socket(fd);
    } else {
        http_response(s, fd, "404 Not Found", "text/plain", "Not found\n");
        close_socket(fd);
    }
}
static void dispatch_command(PTJSource& s, Socket fd, const char* command, uint64_t received) {
    if (std::strcmp(command, "PING") == 0) {
        uint64_t response[2]{received, mono_ns()};
        if (write_all(s, fd, response, sizeof(response), mono_ns() + 100000000ULL) == IOResult::Ok)
            ++s.stats.pings;
        close_socket(fd);
    } else if (!std::strcmp(command, "CONTEXT")) {
        PTJCaptureContext context;
        {
            std::lock_guard<std::mutex> lock(s.mutex);
            if (s.running && s.service_generation) {
                context.capture_session_id = s.session;
                context.service_generation = s.service_generation;
            }
        }
        // No attach/unknown owner: close without a response. Zero is not a generation.
        if (context.capture_session_id && context.service_generation)
            write_all(s, fd, &context, sizeof(context), mono_ns() + 100000000ULL);
        close_socket(fd);
    } else if (!std::strcmp(command, "JPEG")) {
        subscribe_jpeg(s, fd, false);
    } else if (!std::strcmp(command, "PAIR")) {
        probe_and_reap_image_clients(s);
        auto client = std::make_shared<Client>(fd, true);
        std::lock_guard<std::mutex> lock(s.mutex);
        if (s.running && !s.client && s.jpeg_clients.empty()) {
            s.client = std::move(client); ++s.stats.connections; ++s.image_generation; s.has_seq = false;
        }
    } else if ((!s.stream_id && !std::strcmp(command, "LABELS")) ||
               (s.stream_id == PTJ_EYE_LEFT && !std::strcmp(command, "EYES"))) {
        reap_stock_clients(s);
        auto client = std::make_shared<Client>(fd, false);
        std::lock_guard<std::mutex> lock(s.mutex);
        if (s.running && s.results_allowed && !s.stock_client) {
            s.stock_client = client;
            ++s.stock_connection;
            try {
                client->writer = std::thread(stock_writer, std::ref(s), std::ref(*client));
            } catch (...) {
                s.stock_client.reset();
            }
        }
    } else close_socket(fd);
}
static PendingState advance_pending(PTJSource& s, PendingClient& p) {
    while (!p.reading_headers) {
        char c;
        const int n = recv(p.fd, &c, 1, 0);
        if (n == 1) {
            if (c == '\n') {
                p.command[p.command_used] = 0;
                p.command_received = mono_ns();
                if (!std::strncmp(p.command, "GET ", 4)) {
                    p.reading_headers = true;
                    p.deadline = p.command_received + 1000000000ULL;
                    break;
                }
                dispatch_command(s, p.fd, p.command, p.command_received);
                p.fd = bad_socket;
                return PendingState::Dispatched;
            }
            if (p.command_used >= sizeof(p.command) - 1) return PendingState::Drop;
            p.command[p.command_used++] = c;
            continue;
        }
        if (n == 0 || !would_block(socket_error())) return PendingState::Drop;
        return mono_ns() >= p.deadline ? PendingState::Drop : PendingState::Keep;
    }
    while (p.reading_headers) {
        char c;
        const int n = recv(p.fd, &c, 1, 0);
        if (n == 1) {
            if (++p.header_bytes > 4096) return PendingState::Drop;
            if (c == '\n') {
                if (++p.header_newlines == 2) {
                    dispatch_http_command(s, p.fd, p.command);
                    p.fd = bad_socket;
                    return PendingState::Dispatched;
                }
            } else if (c != '\r') {
                p.header_newlines = 0;
            }
            continue;
        }
        if (n == 0 || !would_block(socket_error())) return PendingState::Drop;
        return mono_ns() >= p.deadline ? PendingState::Drop : PendingState::Keep;
    }
    return mono_ns() >= p.deadline ? PendingState::Drop : PendingState::Keep;
}
static void configure_client_socket(const PTJSource& s, Socket fd) {
    nonblocking(fd);
    int one = 1, buffer = s.timeout_ms > 200 ? 262144 : 32768;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<const char*>(&one), sizeof(one));
    setsockopt(fd, SOL_SOCKET, SO_KEEPALIVE, reinterpret_cast<const char*>(&one), sizeof(one));
#if defined(__linux__)
    int idle = 10, interval = 3, count = 3;
    setsockopt(fd, IPPROTO_TCP, TCP_KEEPIDLE, &idle, sizeof(idle));
    setsockopt(fd, IPPROTO_TCP, TCP_KEEPINTVL, &interval, sizeof(interval));
    setsockopt(fd, IPPROTO_TCP, TCP_KEEPCNT, &count, sizeof(count));
#if defined(TCP_USER_TIMEOUT)
    unsigned int user_timeout_ms = 15000;
    setsockopt(fd, IPPROTO_TCP, TCP_USER_TIMEOUT, &user_timeout_ms, sizeof(user_timeout_ms));
#endif
#endif
    setsockopt(fd, SOL_SOCKET, SO_SNDBUF, reinterpret_cast<const char*>(&buffer), sizeof(buffer));
}
static void server_loop(PTJSource& s) {
    static constexpr size_t max_pending_clients = 16;
    std::vector<PendingClient> pending_clients;
    std::vector<PollFD> polls;
    while (s.running) {
        reap_stock_clients(s);
        reap_jpeg_clients(s);
        // Detect an idle subscriber disappearing, even when there are no sources.
        std::shared_ptr<Client> current, active_stock;
        bool has_stock = false, has_jpeg = false;
        {
            std::lock_guard<std::mutex> lock(s.mutex);
            current = s.client;
            active_stock = s.stock_client;
            has_stock = active_stock != nullptr || !s.retired_stock_clients.empty();
            has_jpeg = !s.jpeg_clients.empty();
        }
        if (current) {
            char c; int n = recv(current->fd, &c, 1, MSG_PEEK);
            if (n == 0 || (n < 0 && !would_block(socket_error()))) drop_client(s, current);
            // Stream connections are receive-only after their command.
            else if (n > 0) drop_client(s, current);
        }
        int wait_ms = (has_stock || current || has_jpeg) ? 20 : 200;
        if (!pending_clients.empty()) wait_ms = std::min(wait_ms, 20);
#if defined(_WIN32)
        // Windows has no self-pipe in WSAPoll; cap idle wait so shutdown stays fast.
        if (wait_ms > 50) wait_ms = 50;
#endif
        polls.clear();
        polls.push_back(PollFD{s.listener, POLLIN, 0});
        polls.push_back(PollFD{s.discovery, POLLIN, 0});
#if !defined(_WIN32)
        const size_t pending_offset = s.wakeup[0] >= 0 ? 3 : 2;
        if (s.wakeup[0] >= 0) polls.push_back(PollFD{s.wakeup[0], POLLIN, 0});
#else
        const size_t pending_offset = 2;
#endif
        for (const auto& p : pending_clients) polls.push_back(PollFD{p.fd, POLLIN, 0});
        if (active_stock && !active_stock->closed) polls.push_back(PollFD{active_stock->fd, POLLIN, 0});
        const int ready = poll_sockets(polls.data(), unsigned(polls.size()), wait_ms);
        const uint64_t now = mono_ns();
#if !defined(_WIN32)
        if (ready > 0 && s.wakeup[0] >= 0 && (polls[2].revents & POLLIN)) {
            char drain[16];
            while (read(s.wakeup[0], drain, sizeof(drain)) > 0) {}
        }
#endif
        if (!pending_clients.empty()) {
            size_t write_idx = 0;
            for (size_t i = 0; i < pending_clients.size(); ++i) {
                auto& p = pending_clients[i];
                const bool has_event = ready > 0 && (polls[pending_offset + i].revents & (POLLIN | POLLERR | POLLHUP | POLLNVAL));
                if (!has_event && now < p.deadline) {
                    if (write_idx != i) pending_clients[write_idx] = p;
                    ++write_idx;
                    continue;
                }
                const PendingState st = has_event ? advance_pending(s, p) : PendingState::Drop;
                if (st == PendingState::Keep) {
                    if (write_idx != i) pending_clients[write_idx] = p;
                    ++write_idx;
                } else if (st == PendingState::Drop && p.fd != bad_socket) {
                    close_socket(p.fd);
                }
            }
            pending_clients.resize(write_idx);
        }
        if (ready <= 0) continue;
        if (polls[1].revents & POLLIN) answer_discovery(s);
        if (!(polls[0].revents & POLLIN)) continue;
        for (unsigned accepted = 0; accepted < 8 && s.running; ++accepted) {
            Socket fd = accept(s.listener, nullptr, nullptr);
            if (fd == bad_socket) break;
            configure_client_socket(s, fd);
            if (pending_clients.size() >= max_pending_clients) {
                close_socket(fd);
                continue;
            }
            PendingClient p{};
            p.fd = fd;
            p.deadline = mono_ns() + 1000000000ULL;
            const PendingState st = advance_pending(s, p);
            if (st == PendingState::Keep) pending_clients.push_back(p);
            else if (st == PendingState::Drop && p.fd != bad_socket) close_socket(p.fd);
        }
    }
    for (auto& p : pending_clients) {
        if (p.fd != bad_socket) close_socket(p.fd);
    }
}


static const char* start_failure_stage = "none";
static int start_failure_code = 0;
extern "C" const char* core_start_stage() { return start_failure_stage; }
extern "C" int core_start_errno() { return start_failure_code; }
extern "C" int core_ptj_start_with_results(const PTJConfig* config, PTJSource** out, bool allowed) {
    start_failure_stage = "none"; start_failure_code = 0;
    if (!out) return -1;
    *out = nullptr;
    PTJConfig c{};
    if (config) { if (config->struct_bytes != sizeof(c)) return -1; c = *config; }
    auto s = std::make_unique<PTJSource>();
    s->results_allowed = allowed;
    s->session = c.session_id ? c.session_id : (mono_ns() ^ (process_id() << 32));
    s->stream_id = c.reserved;
    s->timeout_ms = c.send_timeout_ms ? c.send_timeout_ms : 100;
#if defined(_WIN32)
    WSADATA wsa{};
    if (WSAStartup(MAKEWORD(2, 2), &wsa)) return -2;
    s->winsock = true;
#endif
    s->listener = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    auto start_fail = [&](const char* stage) {
        start_failure_stage = stage; start_failure_code = socket_error();
        if (s->listener != bad_socket) close_socket(s->listener);
        if (s->discovery != bad_socket) close_socket(s->discovery);
#if defined(_WIN32)
        WSACleanup();
#endif
        return -2;
    };
    if (s->listener == bad_socket) return start_fail("socket");
    int one = 1;
#if !defined(_WIN32)
    if (setsockopt(s->listener, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one))) return start_fail("setsockopt");
#else
    if (setsockopt(s->listener, SOL_SOCKET, SO_EXCLUSIVEADDRUSE, reinterpret_cast<const char*>(&one), sizeof(one))) return start_fail("setsockopt");
#endif
    sockaddr_in address{}; address.sin_family = AF_INET;
    address.sin_port = htons(c.port ? c.port : 45681); address.sin_addr.s_addr = htonl(INADDR_ANY);
    if (bind(s->listener, reinterpret_cast<sockaddr*>(&address), sizeof(address))) return start_fail("bind");
    if (listen(s->listener, 8)) return start_fail("listen");
    nonblocking(s->listener);
    s->discovery = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s->discovery == bad_socket) return start_fail("discovery_socket");
    if (bind(s->discovery, reinterpret_cast<sockaddr*>(&address), sizeof(address)))
        return start_fail("discovery_bind");
    nonblocking(s->discovery);
#if !defined(_WIN32)
    if (pipe(s->wakeup) == 0) {
        for (int fd : s->wakeup) {
            fcntl(fd, F_SETFD, FD_CLOEXEC);
            fcntl(fd, F_SETFL, fcntl(fd, F_GETFL, 0) | O_NONBLOCK);
        }
    } else {
        s->wakeup[0] = s->wakeup[1] = -1;
    }
#endif
    try {
        s->worker = std::thread(encode_loop, std::ref(*s));
        s->server = std::thread(server_loop, std::ref(*s));
    } catch (...) {
        start_failure_stage = "threads"; start_failure_code = EAGAIN;
        ptj_stop(s.get()); return -3;
    }
    *out = s.release(); return 0;
}
extern "C" int ptj_start(const PTJConfig* config, PTJSource** out) {
    return core_ptj_start_with_results(config, out, true);
}
extern "C" uint64_t ptj_session_id(const PTJSource* s) { return s ? s->session : 0; }
extern "C" void core_ptj_allow_results(PTJSource* s, bool allowed) {
    bool notify = false;
    {
        std::lock_guard<std::mutex> lock(s->mutex);
        s->results_allowed = allowed;
        if (!allowed && s->stock_client) {
            cancel_stock_client_locked(*s, s->stock_client);
            notify = true;
        }
    }
    if (notify) s->stock_changed.notify_all();
}
extern "C" PTJ_API int core_ptj_bind_capture_context(PTJSource* s, uint64_t session, uint64_t generation) {
    if (!s || !generation) return PTJ_INVALID;
    std::lock_guard<std::mutex> lock(s->mutex);
    if (!s->running) return PTJ_STOPPED;
    if (session != s->session) return PTJ_WRONG_SESSION;
    if (s->service_generation && s->service_generation != generation) return PTJ_INVALID;
    s->service_generation = generation;
    return PTJ_ACCEPTED;
}
extern "C" PTJ_API uint64_t core_ptj_stock_subscription(const PTJSource* s) {
    if (!s) return 0;
    std::lock_guard<std::mutex> lock(s->mutex);
    return s->running && s->stock_client && !s->stock_client->closed ? s->stock_connection : 0;
}
template<class Record>
static int submit_result(PTJSource* s, const Record* record, uint64_t subscription, uint32_t stream) {
    if (!s || !record) return PTJ_INVALID;
    if (s->stream_id != stream) return PTJ_INVALID;
    std::unique_lock<std::mutex> lock(s->mutex, std::try_to_lock);
    if (!lock.owns_lock()) return PTJ_BUSY;
    if (!s->running) return PTJ_STOPPED;
    if (record->capture_session_id != s->session) return PTJ_WRONG_SESSION;
    if (!s->stock_client || subscription != s->stock_connection) return PTJ_NO_SUBSCRIBER;
    if (s->stock_size == s->stock_records.size()) return PTJ_FULL;
    auto& packet = s->stock_records[(s->stock_head + s->stock_size++) % s->stock_records.size()];
    packet.size = sizeof(Record);
    std::memcpy(packet.bytes.data(), record, packet.size);
    lock.unlock();
    s->stock_changed.notify_all();
    return PTJ_ACCEPTED;
}
extern "C" PTJ_API int core_ptj_submit_stock(PTJSource* s, const PTJStockRecord* record, uint64_t subscription) {
    return submit_result(s, record, subscription, PTJ_MOUTH);
}
extern "C" int core_ptj_submit_eye(PTJSource* s, const PTJEyeRecord* record, uint64_t subscription) {
    return submit_result(s, record, subscription, PTJ_EYE_LEFT);
}
static int submit_frame(PTJSource* s, const uint8_t* pixels, uint32_t stride, const PTJMeta* meta,
                        uint64_t capture_copy_ns, bool borrowed, uint64_t subscription) {
    if (!s) return PTJ_INVALID;
    ++s->stats.submit_calls;
    if (!pixels || !meta || stride < PTJ_WIDTH || (meta->flags & ~uint32_t(PTJ_REPLAY)) ||
        (borrowed && (!capture_copy_ns || !subscription))) {
        ++s->stats.drop_invalid; return PTJ_INVALID;
    }
    std::unique_lock<std::mutex> lock(s->mutex, std::try_to_lock);
    if (!lock.owns_lock()) { ++s->stats.drop_busy; return PTJ_BUSY; }
    if (!s->running) { ++s->stats.drop_stopped; return PTJ_STOPPED; }
    if (meta->session_id != s->session) { ++s->stats.drop_session; return PTJ_WRONG_SESSION; }
    if ((!s->client && s->jpeg_clients.empty()) || (borrowed && s->image_generation != subscription)) {
        ++s->stats.drop_no_subscriber; return PTJ_NO_SUBSCRIBER;
    }
    if (s->has_seq && meta->source_seq <= s->last_seen_seq) {
        ++s->stats.drop_duplicate; return PTJ_DUPLICATE;
    }
    s->has_seq = true; s->last_seen_seq = meta->source_seq;
    if (s->pending >= 0) { ++s->stats.drop_full; return PTJ_FULL; }
    const int slot = s->processing == 0 ? 1 : 0;
    Frame& f = s->frames[size_t(slot)];
    if (borrowed) {
        f.pixels = pixels; f.copy_ns = capture_copy_ns;
        ++s->borrow.admissions; ++s->borrow.active;
        s->borrow.last_admitted_address = uint64_t(reinterpret_cast<uintptr_t>(pixels));
        s->borrow.last_admitted_seq = meta->source_seq; s->borrow.last_subscription = subscription;
    } else {
        const uint64_t begin = mono_ns();
        if (stride == PTJ_WIDTH) std::memcpy(f.copy_pixels.data(), pixels, PTJ_PIXELS);
        else for (size_t row = 0; row < PTJ_HEIGHT; ++row)
            std::memcpy(f.copy_pixels.data() + row * PTJ_WIDTH, pixels + row * stride, PTJ_WIDTH);
        const uint64_t copy_done = mono_ns(), copy_ns = copy_done - begin;
        f.pixels = f.copy_pixels.data(); f.copy_ns = capture_copy_ns ? capture_copy_ns : copy_done;
        ++s->stats.copy_count; s->stats.copy_total_ns += copy_ns;
        s->stats.copy_last_ns = copy_ns; atomic_max(s->stats.copy_max_ns, copy_ns);
    }
    f.meta = *meta; f.client = s->client; f.borrowed = borrowed;
    f.subscription = borrowed ? subscription : s->image_generation;
    s->pending = slot; // Mutex publishes pointer + metadata + subscription as one lease.
    ++s->stats.enqueued;
    atomic_max(s->stats.queue_peak, uint64_t(1 + (s->processing >= 0)));
    lock.unlock(); s->changed.notify_one();
    return PTJ_ACCEPTED;
}
extern "C" int ptj_submit_capture(PTJSource* s, const uint8_t* pixels, uint32_t stride,
                                 const PTJMeta* meta, uint64_t capture_copy_ns) {
    return submit_frame(s, pixels, stride, meta, capture_copy_ns, false, 0);
}
extern "C" int core_ptj_submit_borrowed(PTJSource* s, const uint8_t* pixels, const PTJMeta* meta,
                                       uint64_t capture_copy_ns, uint64_t subscription) {
    return submit_frame(s, pixels, PTJ_WIDTH, meta, capture_copy_ns, true, subscription);
}
extern "C" int core_ptj_get_borrow_stats(const PTJSource* s, CoreBorrowStats* out) {
    if (!s || !out) return -1;
    std::lock_guard<std::mutex> lock(s->mutex); *out = s->borrow; return 0;
}
extern "C" uint64_t core_ptj_image_subscription(const PTJSource* s) {
    if (!s) return 0;
    std::lock_guard<std::mutex> lock(s->mutex);
    return s->client || !s->jpeg_clients.empty() ? s->image_generation : 0;
}
extern "C" int core_ptj_bind_camera_catalog(PTJSource* s, uint16_t mouth, uint16_t left, uint16_t right) {
    std::lock_guard<std::mutex> lock(s->mutex);
    s->camera_ports = {mouth, left, right};
    ip_mreq group{};
    inet_pton(AF_INET, "239.255.255.250", &group.imr_multiaddr);
    group.imr_interface.s_addr = htonl(INADDR_ANY);
    return setsockopt(s->discovery, IPPROTO_IP, IP_ADD_MEMBERSHIP,
               reinterpret_cast<const char*>(&group), sizeof(group)) ? socket_error() : 0;
}
extern "C" void core_ptj_reset_capture_epoch(PTJSource* s) {
    if (!s) return;
    std::lock_guard<std::mutex> lock(s->mutex);
    s->has_seq = false;
    s->last_seen_seq = 0;
    for (const auto& client : s->jpeg_clients) {
        std::lock_guard<std::mutex> client_lock(client->mutex);
        client->has_after_seq = false;
        client->after_seq = 0;
    }
}
static void signal_stop_locked(PTJSource& s) {
    s.running = false;
    clear_pending(s, true);
    for (const auto& client : s.jpeg_clients) {
        std::lock_guard<std::mutex> client_lock(client->mutex);
        client->changed.notify_all();
    }
    if (s.stock_client) s.stock_client->closed = true;
    for (const auto& client : s.retired_stock_clients) client->closed = true;
    s.stock_changed.notify_all();
#if !defined(_WIN32)
    if (s.wakeup[1] >= 0) {
        const char wake = 1;
        const ssize_t written = write(s.wakeup[1], &wake, 1);
        (void)written;
    }
#endif
}
extern "C" void core_ptj_begin_stop(PTJSource* s) {
    if (!s) return;
    {
        std::lock_guard<std::mutex> lock(s->mutex);
        signal_stop_locked(*s);
    }
    s->changed.notify_all();
}
extern "C" int ptj_get_stats(const PTJSource* s, PTJStats* stats) {
    if (!s || !stats) return -1;
    *stats = {}; stats->struct_bytes = sizeof(*stats); stats->session_id = s->session;
    stats->running = s->running;
    {
        std::lock_guard<std::mutex> lock(s->mutex);
        stats->connected = s->client ? 1 : s->jpeg_clients.size();
        stats->queue_in_use = uint64_t((s->pending >= 0) + (s->processing >= 0));
    }
#define PTJ_LOAD(n) stats->n = s->stats.n.load(std::memory_order_relaxed);
    PTJ_COUNTER_FIELDS(PTJ_LOAD)
#undef PTJ_LOAD
    return 0;
}
extern "C" void ptj_stop(PTJSource* s) {
    if (!s) return;
    std::lock_guard<std::mutex> stop_lock(s->stop_mutex);
    core_ptj_begin_stop(s);
    if (s->server.joinable()) s->server.join();
    if (s->worker.joinable()) s->worker.join();
    std::vector<std::shared_ptr<Client>> clients;
    std::vector<std::shared_ptr<Client>> stock_clients;
    {
        std::lock_guard<std::mutex> lock(s->mutex);
        clients = s->jpeg_clients;
        if (s->stock_client) stock_clients.push_back(s->stock_client);
        for (const auto& sc : s->retired_stock_clients) stock_clients.push_back(sc);
    }
    for (const auto& client : clients)
        if (client->writer.joinable()) client->writer.join();
    for (const auto& client : stock_clients)
        if (client->writer.joinable()) client->writer.join();
    // Never append END behind a failed/partial frame; close terminates that connection.
    std::shared_ptr<Client> current;
    {
        std::lock_guard<std::mutex> lock(s->mutex);
        current = std::move(s->client);
        s->jpeg_clients.clear();
        s->stock_client.reset();
        s->retired_stock_clients.clear();
        s->stock_size = 0;
    }
    clients.clear(); // Close every socket before the last WSACleanup cancels outstanding I/O.
    stock_clients.clear();
    if (current) {
        PTJHeader h{}; std::memcpy(h.magic, "PTJ1", 4);
        h.version = 1; h.header_bytes = 128; h.flags = PTJ_END; h.session_id = s->session;
        h.width = PTJ_WIDTH; h.height = PTJ_HEIGHT; h.quality = 95;
        emit(*s, current->fd, h, nullptr, 0, 0, true);
        current.reset();
    }
    if (s->listener != bad_socket) { close_socket(s->listener); s->listener = bad_socket; }
    if (s->discovery != bad_socket) { close_socket(s->discovery); s->discovery = bad_socket; }
#if !defined(_WIN32)
    for (int& fd : s->wakeup) {
        if (fd >= 0) { close(fd); fd = -1; }
    }
#endif
#if defined(_WIN32)
    if (s->winsock) { WSACleanup(); s->winsock = false; }
#endif
}
extern "C" void ptj_destroy(PTJSource* s) { if (s) { ptj_stop(s); delete s; } }

extern "C" int ptj_submit(PTJSource* s, const uint8_t* pixels, uint32_t stride, const PTJMeta* meta) {
    return ptj_submit_capture(s, pixels, stride, meta, 0);
}
