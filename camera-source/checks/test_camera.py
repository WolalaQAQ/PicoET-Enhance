"""Actual rebuilt C++ bridge and same-core copy-API integration, localhost only."""
import argparse
import ctypes as C
import io
import json
import os
import pathlib
import re
import socket
import struct
import sys
import threading
import time
import unittest
import zlib
from PIL import Image

sys.dont_write_bytecode = True
ROOT = pathlib.Path(__file__).resolve().parent
BUILD = pathlib.Path(os.environ.get('PTJ_HOST_BUILD', ROOT.parent/'build-host'))


def split_lanes(raw):
    # Independent byte-wise reference for the camera5 interleaved 400px rows.
    return [b''.join(raw[row*400:(row+1)*400] for row in range(lane, 1600, 4)) for lane in range(4)]
COUNTERS = ('callbacks disarmed stale_epoch gate_busy other_camera null_header null_pixels bad_length '
            'bad_format missing_identity missing_sensor duplicate backwards sensor_duplicate sensor_backwards '
            'identity_gaps identity_missing submitted accepted no_subscriber native_duplicate native_busy '
            'native_full native_stopped native_error last_identity last_sensor_ns last_vendor_ns '
            'last_byte_count first_identity').split()


class Meta(C.Structure):
    _fields_ = [(n, C.c_uint64) for n in ('session_id source_seq sensor_ns vendor_ns eye0_sensor_ns '
                                        'eye1_sensor_ns mouth_sensor_ns raw_identity').split()] + [
        ('flags', C.c_uint32), ('reserved', C.c_uint32)]


class Stats(C.Structure):
    _fields_ = [(n, C.c_uint64) for n in ['armed', 'epoch', 'in_flight', 'identity_fault'] + COUNTERS]


Submit = C.CFUNCTYPE(C.c_int, C.c_void_p, C.c_void_p, C.c_uint32, C.POINTER(Meta))
SubmitStream = C.CFUNCTYPE(C.c_int, C.c_void_p, C.c_uint32, C.c_void_p, C.c_uint32, C.POINTER(Meta))
CaptureEpoch = C.CFUNCTYPE(C.c_uint64, C.c_void_p)
DLL = C.CDLL(str(BUILD / 'camera_bridge_test.dll'))
DLL.camtest_create.restype = C.c_void_p
DLL.camtest_destroy.argtypes = [C.c_void_p]
DLL.camtest_arm.argtypes = [C.c_void_p, C.c_void_p, C.c_uint64, Submit]
DLL.camtest_arm_streams.argtypes = [C.c_void_p, C.c_void_p, C.c_uint64, SubmitStream]
DLL.camtest_arm_cycles.argtypes = [C.c_void_p, C.c_void_p, C.c_uint64, Submit, CaptureEpoch]
DLL.camtest_arm_cycles_ext.argtypes = [C.c_void_p, C.c_void_p, C.c_uint64, Submit, CaptureEpoch, CaptureEpoch]
DLL.camtest_ticket.argtypes = [C.c_void_p]
DLL.camtest_ticket.restype = C.c_uint64
DLL.camtest_frame.argtypes = [C.c_void_p, C.c_uint64, C.c_void_p, C.c_void_p]
DLL.camtest_detach.argtypes = [C.c_void_p]
DLL.camtest_stats.argtypes = [C.c_void_p, C.POINTER(Stats)]
DLL.camtest_guard.argtypes = [C.c_void_p, C.c_uint32]
DLL.camtest_guard.restype = C.c_int
DLL.camtest_command.argtypes = [C.c_char_p, C.c_uint64, C.c_uint64, C.POINTER(C.c_uint64), C.POINTER(C.c_int)]
DLL.camtest_command.restype = C.c_int

NATIVE = C.CDLL(str(BUILD / 'camera_source_test.dll'))


class Config(C.Structure):
    _fields_ = [('struct_bytes', C.c_uint32), ('port', C.c_uint16), ('reserved', C.c_uint16),
                ('send_timeout_ms', C.c_uint32), ('reserved2', C.c_uint32), ('session_id', C.c_uint64)]


NATIVE_COUNTERS = re.findall(r'X\((\w+)\)', (ROOT.parent / 'core/ptj_source.h').read_text())


class NativeStats(C.Structure):
    _fields_ = [(n, C.c_uint64) for n in
                ['struct_bytes', 'session_id', 'running', 'connected', 'queue_in_use'] + NATIVE_COUNTERS]


NATIVE.ptj_start.argtypes = [C.POINTER(Config), C.POINTER(C.c_void_p)]
NATIVE.ptj_start.restype = C.c_int
NATIVE.ptj_session_id.argtypes = [C.c_void_p]
NATIVE.ptj_session_id.restype = C.c_uint64
NATIVE.ptj_get_stats.argtypes = [C.c_void_p, C.POINTER(NativeStats)]
NATIVE.ptj_stop.argtypes = [C.c_void_p]
NATIVE.ptj_destroy.argtypes = [C.c_void_p]

WIRE = struct.Struct('<4sHHII12Q4I')
WIRE_NAMES = ('magic version header_bytes payload_bytes flags session_id source_seq sensor_ns vendor_ns '
              'copy_mono_ns encode_begin_ns encode_end_ns emit_mono_ns eye0_sensor_ns eye1_sensor_ns '
              'mouth_sensor_ns raw_identity width height raw_crc32 quality').split()
OBSERVATIONS = []


def wait(predicate, seconds=2):
    deadline = time.perf_counter() + seconds
    while not predicate():
        if time.perf_counter() >= deadline:
            raise AssertionError('predicate timeout')
        time.sleep(.001)


def exact(sock, n):
    data = bytearray()
    while len(data) < n:
        part = sock.recv(n - len(data))
        if not part:
            raise EOFError('unexpected EOF')
        data += part
    return bytes(data)


def packet(sock):
    h = dict(zip(WIRE_NAMES, WIRE.unpack(exact(sock, 128))))
    return h, exact(sock, h['payload_bytes'])


class Frame:
    def __init__(self, identity=1, sensor=None, vendor=None, length=819200, camera=5, fmt=36,
                 image=None, pixels=None):
        self.image = image if image is not None else bytes((p * 13 + p // 400) & 255 for p in range(819200))
        self.buffer = (C.c_uint8 * len(self.image)).from_buffer_copy(self.image)
        self.listener = C.create_string_buffer(24)
        struct.pack_into('<I', self.listener, 16, camera)
        self.header = C.create_string_buffer(128)
        struct.pack_into('<III', self.header, 8, 819200, 1, fmt)
        self.sensor = 1000000000 + identity * 11111111 if sensor is None else sensor
        self.vendor = 2000000000 + identity * 11111111 if vendor is None else vendor
        struct.pack_into('<QQ', self.header, 24, self.sensor, self.vendor)
        struct.pack_into('<Q', self.header, 48, identity)
        struct.pack_into('<I', self.header, 60, length)
        struct.pack_into('<Q', self.header, 96, C.addressof(self.buffer) if pixels is None else pixels)


class Bridge:
    def __init__(self, callback=None, session=777):
        self.handle = DLL.camtest_create()
        self.records = []
        self.callback = Submit(callback or self.record)
        self.session = session

    def record(self, target, address, stride, meta):
        pixels = b''.join(C.string_at(address + row * stride, 400) for row in range(400))
        m = Meta.from_buffer_copy(bytes(meta.contents))
        self.records.append((target, address, stride, m, pixels))
        return 0

    def arm(self, source=1234, session=None, callback=None):
        if callback:
            self.callback = callback
        if session is not None:
            self.session = session
        DLL.camtest_arm(self.handle, source, self.session, self.callback)

    def frame(self, frame, epoch=None):
        DLL.camtest_frame(self.handle, self.ticket() if epoch is None else epoch,
                          frame.listener, frame.header)

    def ticket(self):
        return DLL.camtest_ticket(self.handle)

    def stats(self):
        stats = Stats()
        DLL.camtest_stats(self.handle, C.byref(stats))
        return {n: getattr(stats, n) for n, _ in stats._fields_}

    def detach(self):
        DLL.camtest_detach(self.handle)

    def close(self):
        if self.handle:
            DLL.camtest_destroy(self.handle)
            self.handle = None


class NativeSource:
    def __init__(self):
        with socket.socket() as probe:
            probe.bind(('127.0.0.1', 0))
            self.port = probe.getsockname()[1]
        self.handle = C.c_void_p()
        config = Config(C.sizeof(Config), self.port, 0, 100, 0, 0)
        assert NATIVE.ptj_start(C.byref(config), C.byref(self.handle)) == 0
        self.session = NATIVE.ptj_session_id(self.handle)
        self.submit = Submit(C.cast(NATIVE.ptj_submit, C.c_void_p).value)

    def stats(self):
        s = NativeStats()
        NATIVE.ptj_get_stats(self.handle, C.byref(s))
        return {n: getattr(s, n) for n, _ in s._fields_}

    def close(self):
        NATIVE.ptj_stop(self.handle)
        OBSERVATIONS.append({'native_integration': self.stats()})
        NATIVE.ptj_destroy(self.handle)


class CameraTests(unittest.TestCase):
    def test_native_camera_cycle_can_reset_raw_identity_but_not_sensor_time(self):
        b = self.bridge()
        current = [1]
        query = CaptureEpoch(lambda _: current[0])
        DLL.camtest_arm_cycles(b.handle, 1234, b.session, b.callback, query)
        b.frame(Frame(identity=20, sensor=1000))
        current[0] = 2
        b.frame(Frame(identity=1, sensor=2000))
        self.assertEqual([row[3].source_seq for row in b.records], [20, 1])
        self.assertEqual([row[3].raw_identity for row in b.records], [20, 1])
        self.assertEqual(b.stats()['identity_fault'], 0)
        current[0] = 3
        b.frame(Frame(identity=1, sensor=1900))
        self.assertEqual((b.stats()['sensor_backwards'], b.stats()['identity_fault']), (1, 1))

    def test_raw_identity_regression_inside_same_native_cycle_still_disarms(self):
        b = self.bridge()
        query = CaptureEpoch(lambda _: 1)
        DLL.camtest_arm_cycles(b.handle, 1234, b.session, b.callback, query)
        b.frame(Frame(identity=20, sensor=1000))
        b.frame(Frame(identity=19, sensor=2000))
        self.assertEqual((b.stats()['backwards'], b.stats()['identity_fault']), (1, 1))

    def test_external_camera_reopen_advances_epoch_and_keeps_bridge_armed(self):
        b = self.bridge()
        current = [1]
        query = CaptureEpoch(lambda _: current[0])
        def advance(_):
            current[0] += 1
            return current[0]
        bump = CaptureEpoch(advance)
        DLL.camtest_arm_cycles_ext(b.handle, 1234, b.session, b.callback, query, bump)
        # 500 -> 1 @ +88 ms -> 2 @ +99 ms: first frame quarantined, second confirms reopen.
        b.frame(Frame(identity=500, sensor=1_000_000_000))
        b.frame(Frame(identity=1, sensor=1_088_000_000))
        b.frame(Frame(identity=2, sensor=1_099_000_000))
        # 2 -> 500 -> 17 @ +300 ms -> 18 @ +311 ms: skips early frames after reopen.
        b.frame(Frame(identity=500, sensor=2_000_000_000))
        b.frame(Frame(identity=17, sensor=2_300_000_000))
        b.frame(Frame(identity=18, sensor=2_311_000_000))
        self.assertEqual([(row[3].source_seq, row[3].reserved) for row in b.records],
                         [(500, 1), (2, 2), (500, 2), (18, 3)])
        self.assertEqual(current[0], 3)
        st = b.stats()
        self.assertEqual((st['backwards'], st['identity_fault'], st['duplicate']), (0, 0, 0))
        self.assertNotEqual(b.ticket(), 0)

        # 1 -> 1 @ +11 ms -> 2 @ +22 ms: fast low-cursor equal-ID reopen advances epoch cleanly.
        b2 = self.bridge()
        current2 = [1]
        query2 = CaptureEpoch(lambda _: current2[0])
        def advance2(_):
            current2[0] += 1
            return current2[0]
        bump2 = CaptureEpoch(advance2)
        DLL.camtest_arm_cycles_ext(b2.handle, 1234, b2.session, b2.callback, query2, bump2)
        b2.frame(Frame(identity=1, sensor=1_000_000_000))
        b2.frame(Frame(identity=1, sensor=1_011_000_000))
        b2.frame(Frame(identity=2, sensor=1_022_000_000))
        self.assertEqual([(row[3].source_seq, row[3].reserved) for row in b2.records], [(1, 1), (2, 2)])
        self.assertEqual((current2[0], b2.stats()['duplicate'], b2.stats()['identity_fault']), (2, 0, 0))

        # Bogus-timestamp candidate cannot fault a real reopen (500@1s -> 17@2s -> 1@1.3s -> 2@1.311s).
        b3 = self.bridge()
        current3 = [1]
        query3 = CaptureEpoch(lambda _: current3[0])
        def advance3(_):
            current3[0] += 1
            return current3[0]
        bump3 = CaptureEpoch(advance3)
        DLL.camtest_arm_cycles_ext(b3.handle, 1234, b3.session, b3.callback, query3, bump3)
        b3.frame(Frame(identity=500, sensor=1_000_000_000))
        b3.frame(Frame(identity=17, sensor=2_000_000_000))
        b3.frame(Frame(identity=1, sensor=1_300_000_000))
        b3.frame(Frame(identity=2, sensor=1_311_000_000))
        self.assertEqual([(row[3].source_seq, row[3].reserved) for row in b3.records], [(500, 1), (2, 2)])
        self.assertEqual((current3[0], b3.stats()['identity_fault']), (2, 0))

    def test_failed_epoch_advance_keeps_pending_reopen_for_retry(self):
        b = self.bridge()
        current = [1]
        fail_once = [True]
        query = CaptureEpoch(lambda _: current[0])
        def advance(_):
            if fail_once[0]:
                fail_once[0] = False
                return 0
            current[0] += 1
            return current[0]
        bump = CaptureEpoch(advance)
        DLL.camtest_arm_cycles_ext(b.handle, 1234, b.session, b.callback, query, bump)
        b.frame(Frame(identity=500, sensor=1_000_000_000))
        b.frame(Frame(identity=1, sensor=1_200_000_000))
        b.frame(Frame(identity=2, sensor=1_211_000_000))
        self.assertEqual([row[3].source_seq for row in b.records], [500])
        self.assertEqual((current[0], b.stats()['last_identity'], b.stats()['no_subscriber']), (1, 500, 1))
        b.frame(Frame(identity=3, sensor=1_222_000_000))
        self.assertEqual([(row[3].source_seq, row[3].reserved) for row in b.records], [(500, 1), (3, 2)])
        self.assertEqual((current[0], b.stats()['identity_fault']), (2, 0))

    def test_prestart_epoch_consumed_by_old_frame_still_recovers_fast_reopen(self):
        b = self.bridge()
        current = [1]
        query = CaptureEpoch(lambda _: current[0])
        def advance(_):
            current[0] += 1
            return current[0]
        bump = CaptureEpoch(advance)
        DLL.camtest_arm_cycles_ext(b.handle, 1234, b.session, b.callback, query, bump)
        # 1) Old camera delivers 500 at epoch 1.
        b.frame(Frame(identity=500, sensor=1_000_000_000))
        # 2) Daemon publishes epoch 2 before START; old camera still delivers 501.
        current[0] = 2
        b.frame(Frame(identity=501, sensor=1_011_111_111))
        # 3) True reopen delivers 1 just 11 ms later, followed by 2.
        b.frame(Frame(identity=1, sensor=1_022_222_222))
        b.frame(Frame(identity=2, sensor=1_033_333_333))
        self.assertEqual([(row[3].source_seq, row[3].reserved) for row in b.records],
                         [(500, 1), (501, 2), (2, 3)])
        self.assertEqual((current[0], b.stats()['identity_fault']), (3, 0))
        self.assertNotEqual(b.ticket(), 0)

    def test_same_cycle_small_regression_or_short_gap_still_disarms(self):
        # Consecutive backwards regression disarms without submitting quarantined frame.
        b1 = self.bridge()
        query = CaptureEpoch(lambda _: 1)
        DLL.camtest_arm_cycles(b1.handle, 1234, b1.session, b1.callback, query)
        b1.frame(Frame(identity=20, sensor=1_000_000_000))
        b1.frame(Frame(identity=19, sensor=1_500_000_000))
        self.assertEqual([row[3].source_seq for row in b1.records], [20])
        b1.frame(Frame(identity=18, sensor=1_511_000_000))
        self.assertEqual((b1.stats()['backwards'], b1.stats()['identity_fault']), (1, 1))

        # Short-gap (< 20 ms) high-ID regression immediately disarms.
        b2 = self.bridge()
        DLL.camtest_arm_cycles(b2.handle, 1234, b2.session, b2.callback, query)
        b2.frame(Frame(identity=500, sensor=1_000_000_000))
        b2.frame(Frame(identity=499, sensor=1_011_111_111))
        self.assertEqual((b2.stats()['backwards'], b2.stats()['identity_fault']), (1, 1))

        # Normal stream resumption discards unconfirmed candidate without epoch bump or sensor fault.
        b3 = self.bridge()
        bumps = [0]
        def advance(_):
            bumps[0] += 1
            return 1 + bumps[0]
        bump = CaptureEpoch(advance)
        DLL.camtest_arm_cycles_ext(b3.handle, 1234, b3.session, b3.callback, query, bump)
        b3.frame(Frame(identity=50000, sensor=1_000_000_000))
        b3.frame(Frame(identity=49999, sensor=1_200_000_000))
        b3.frame(Frame(identity=50001, sensor=1_211_000_000))
        # Candidate with bogus future timestamp cannot fault committed stream resumption.
        b3.frame(Frame(identity=10, sensor=5_000_000_000))
        b3.frame(Frame(identity=50002, sensor=1_222_000_000))
        # Implausible jump from low candidate (50002 -> 1 -> 49999) is not confirmed.
        b3.frame(Frame(identity=1, sensor=1_500_000_000))
        b3.frame(Frame(identity=49999, sensor=1_511_000_000))
        # High-ID small regression + duplicate (even after a 320000B 2-eye frame) must not bump epoch.
        b3.frame(Frame(identity=50001, sensor=1_800_000_000))
        b3.frame(Frame(identity=50002, sensor=1_811_000_000))
        b3.frame(Frame(identity=1, sensor=1_900_000_000, length=320000))
        b3.frame(Frame(identity=50001, sensor=2_000_000_000))
        b3.frame(Frame(identity=50002, sensor=2_011_000_000))
        self.assertEqual([row[3].source_seq for row in b3.records], [50000, 50001, 50002])
        self.assertEqual((bumps[0], b3.stats()['identity_fault'], b3.stats()['duplicate']), (0, 0, 2))

    def setUp(self):
        self.bridges = []
        self.natives = []
        self.sock = None

    def bridge(self, **kwargs):
        b = Bridge(**kwargs)
        self.bridges.append(b)
        return b

    def native(self):
        n = NativeSource()
        self.natives.append(n)
        return n

    def tearDown(self):
        for b in self.bridges:
            if b.handle:
                b.detach()
                OBSERVATIONS.append({'camera': b.stats()})
                b.close()
        for n in self.natives:
            n.close()
        if self.sock:
            self.sock.close()

    def test_01_default_disarmed_never_touches_borrowed_frame(self):
        b = self.bridge()
        DLL.camtest_frame(b.handle, b.ticket(), 1, 1)  # Deliberately unreadable addresses.
        self.assertEqual((b.stats()['callbacks'], b.stats()['disarmed'], len(b.records)), (1, 1, 0))

    def test_02_lane2_matches_independent_interleaved_reference(self):
        b = self.bridge()
        b.arm()
        f = Frame(identity=571)
        b.frame(f)
        self.assertEqual(len(b.records), 1)
        target, address, stride, meta, image = b.records[0]
        self.assertEqual((target, address, stride), (1234, C.addressof(f.buffer) + 800, 1600))
        self.assertEqual(image, split_lanes(f.image)[2])
        self.assertEqual(len(image), 160000)
        self.assertNotEqual(image, split_lanes(f.image)[0])

    def test_03_original_identity_times_and_memory_not_mutated(self):
        b = self.bridge()
        b.arm()
        f = Frame(identity=1234567, sensor=99887766, vendor=55443322)
        original = (bytes(f.header), bytes(f.listener), bytes(f.buffer))
        b.frame(f)
        meta = b.records[0][3]
        self.assertEqual((meta.session_id, meta.source_seq, meta.raw_identity), (777, 1234567, 1234567))
        self.assertEqual((meta.sensor_ns, meta.vendor_ns), (99887766, 55443322))
        self.assertEqual((meta.eye0_sensor_ns, meta.eye1_sensor_ns, meta.mouth_sensor_ns), (99887766,) * 3)
        self.assertEqual(meta.flags, 0)
        self.assertEqual((bytes(f.header), bytes(f.listener), bytes(f.buffer)), original)

    def test_04_blob_length_allows_tail_up_to_2mib(self):
        b = self.bridge()
        b.arm()
        for i, length in enumerate([640000, 819200, 2097152], 1):
            b.frame(Frame(identity=i, length=length))
        self.assertEqual(len(b.records), 3)
        for i, length in enumerate([0, 639999, 2097153], 4):
            b.frame(Frame(identity=i, length=length, pixels=1))
        self.assertEqual(b.stats()['bad_length'], 3)
        self.assertEqual(len(b.records), 3)

    def test_05_other_camera_null_and_format_rejected_before_pixels(self):
        b = self.bridge()
        b.arm()
        wrong = Frame(camera=4)
        DLL.camtest_frame(b.handle, b.ticket(), wrong.listener, 1)
        DLL.camtest_frame(b.handle, b.ticket(), wrong.listener, None)
        good = Frame()
        DLL.camtest_frame(b.handle, b.ticket(), good.listener, None)
        b.frame(Frame(pixels=0))
        b.frame(Frame(fmt=32, pixels=1))
        st = b.stats()
        self.assertEqual((st['other_camera'], st['null_header'], st['null_pixels'], st['bad_format']), (2, 1, 1, 1))
        self.assertEqual(st['submitted'], 0)

    def test_06_missing_identity_or_sensor_never_numbered(self):
        b = self.bridge()
        b.arm()
        b.frame(Frame(identity=0))
        b.frame(Frame(identity=50, sensor=0))
        self.assertEqual(len(b.records), 0)
        b.frame(Frame(identity=100))
        self.assertEqual(b.records[0][3].source_seq, 100)
        self.assertEqual((b.stats()['missing_identity'], b.stats()['missing_sensor']), (1, 1))

    def test_07_duplicate_identity_not_refreshed_and_regression_disarms(self):
        b = self.bridge()
        b.arm()
        b.frame(Frame(identity=10))
        b.frame(Frame(identity=10, sensor=9999999999))
        self.assertEqual(len(b.records), 1)
        b.frame(Frame(identity=9))
        self.assertEqual((b.stats()['backwards'], b.stats()['identity_fault'], b.ticket()), (1, 1, 0))
        b.frame(Frame(identity=11))
        self.assertEqual(len(b.records), 1)
        b.detach()
        b.arm(session=888)
        b.frame(Frame(identity=1))
        self.assertEqual(b.records[-1][3].session_id, 888)
        self.assertEqual(b.stats()['identity_fault'], 0)

    def test_08_sensor_duplicates_and_regression_not_fabricated(self):
        b = self.bridge()
        b.arm()
        b.frame(Frame(identity=1, sensor=1000))
        b.frame(Frame(identity=2, sensor=1000))
        self.assertEqual(len(b.records), 1)
        b.frame(Frame(identity=3, sensor=2000))
        self.assertEqual(b.stats()['identity_missing'], 1)
        b.frame(Frame(identity=4, sensor=1900))
        self.assertEqual((b.stats()['sensor_duplicate'], b.stats()['sensor_backwards'], b.ticket()), (1, 1, 0))

    def test_09_old_callback_ticket_cannot_enter_restarted_owner(self):
        b = self.bridge()
        b.arm()
        old = b.ticket()
        b.detach()
        b.arm(session=888)
        b.frame(Frame(identity=1), epoch=old)
        self.assertEqual(len(b.records), 0)
        b.frame(Frame(identity=1))
        self.assertEqual(b.records[0][3].session_id, 888)
        self.assertEqual(b.stats()['stale_epoch'], 1)

    def test_10_detach_waits_for_inflight_before_handle_can_be_destroyed(self):
        entered, release, finished = threading.Event(), threading.Event(), threading.Event()
        def slow_submit(target, address, stride, meta):
            entered.set()
            release.wait(2)
            return 0
        b = self.bridge(callback=slow_submit)
        b.arm()
        f = Frame()
        producer = threading.Thread(target=b.frame, args=(f,))
        producer.start()
        self.assertTrue(entered.wait(1))
        old = b.ticket()
        def stop():
            b.detach()
            finished.set()
        controller = threading.Thread(target=stop)
        controller.start()
        try:
            wait(lambda: b.ticket() == 0)
            self.assertFalse(finished.is_set())
            self.assertEqual(b.stats()['in_flight'], 1)
            b.frame(Frame(identity=2), epoch=old)
        finally:
            release.set()
            producer.join(2)
            controller.join(2)
        self.assertTrue(finished.is_set())
        self.assertFalse(producer.is_alive() or controller.is_alive())
        self.assertEqual((b.stats()['in_flight'], b.stats()['submitted']), (0, 1))

    def test_11_real_native_no_subscriber_never_reads_pixel_pointer(self):
        n = self.native()
        b = self.bridge()
        b.arm(n.handle, n.session, n.submit)
        b.frame(Frame(pixels=1))  # Native returns NO_SUBSCRIBER without touching this address.
        self.assertEqual((b.stats()['no_subscriber'], n.stats()['copy_count'], n.stats()['encoded']), (1, 0, 0))

    def test_12_real_native_pair_stride_and_copy_lifetime(self):
        n = self.native()
        self.sock = socket.create_connection(('127.0.0.1', n.port), timeout=2)
        self.sock.sendall(b'PAIR\n')
        wait(lambda: n.stats()['connected'] == 1)
        b = self.bridge()
        b.arm(n.handle, n.session, n.submit)
        f = Frame(identity=567890)
        expected = split_lanes(f.image)[2]
        b.frame(f)
        C.memset(f.buffer, 0xEA, len(f.buffer))
        h, raw = packet(self.sock)
        jh, jpeg = packet(self.sock)
        self.assertEqual((h['flags'], jh['flags']), (2, 1))
        self.assertEqual(raw, expected)
        self.assertEqual((h['session_id'], h['source_seq'], h['raw_identity']), (n.session, 567890, 567890))
        self.assertEqual(h['raw_crc32'], zlib.crc32(expected))
        for key in ['session_id', 'source_seq', 'sensor_ns', 'vendor_ns', 'eye0_sensor_ns',
                    'eye1_sensor_ns', 'mouth_sensor_ns', 'raw_identity', 'raw_crc32']:
            self.assertEqual(h[key], jh[key])
        decoded = Image.open(io.BytesIO(jpeg))
        self.assertEqual((decoded.size, decoded.mode), ((400, 400), 'L'))

    def test_13_native_admission_result_accounting(self):
        answer = [0]
        b = self.bridge(callback=lambda *unused: answer[0])
        b.arm()
        for result in range(8):
            answer[0] = result
            b.frame(Frame(identity=1 + result))
        st = b.stats()
        self.assertEqual(st['submitted'], 8)
        self.assertEqual([st[n] for n in ['accepted', 'no_subscriber', 'native_duplicate', 'native_busy',
                                        'native_full', 'native_stopped', 'native_error']], [1, 1, 1, 1, 1, 1, 2])

    def test_14_guards_enforce_pinned_full_window(self):
        expected = bytes.fromhex('ff4303d1f94300f9f85f09a9f6570aa9f44f0ba9fd7b0ca9fd03039157d03bd5')
        guard = (ROOT.parent / 'camera/guard_spec.h').read_text()
        self.assertIn('0xC51A2999AF634D51ULL', guard)
        self.assertIn('0x36c1c', guard)
        self.assertIn('/system/lib64/libpxreyetrackingservice.so', guard)
        actual = bytes(int(x, 16) for x in re.findall(r'0x([0-9a-f]{2})(?=[,\n])',
                       re.search(r'BYTES\[32\]\s*=\s*\{(.*?)\}', guard, re.S).group(1)))
        self.assertEqual(actual, expected)
        window = C.create_string_buffer(expected, 32)
        self.assertEqual(DLL.camtest_guard(window, 0), 1)
        for index in range(32):
            altered = bytearray(expected)
            altered[index] ^= 1
            self.assertEqual(DLL.camtest_guard(C.create_string_buffer(bytes(altered), 32), 0), 0)
        patched = bytearray(expected)
        struct.pack_into('<I', patched, 0, 0x14000100)
        self.assertEqual(DLL.camtest_guard(C.create_string_buffer(bytes(patched), 32), 1), 1)
        for index in range(4, 32):
            altered = bytearray(patched)
            altered[index] ^= 1
            self.assertEqual(DLL.camtest_guard(C.create_string_buffer(bytes(altered), 32), 1), 0)

    def test_15_control_binds_owner_and_monotonic_command_id(self):
        command_id = C.c_uint64(0)
        operation = C.c_int(0)
        def parse(line):
            return DLL.camtest_command(line, 0xABC, 3, C.byref(command_id), C.byref(operation))
        self.assertEqual(parse(b'0000000000000abc 4 start\n'), 0)
        self.assertEqual((command_id.value, operation.value), (4, 1))
        self.assertEqual(parse(b'abc 5 stop\n'), 0)
        self.assertEqual((command_id.value, operation.value), (5, 2))
        self.assertEqual(parse(b'abc 3 start\n'), 1)
        self.assertEqual(parse(b'abc 2 stop\n'), 1)
        self.assertEqual(parse(b'abd 99 start\n'), -3)
        self.assertEqual(parse(b'abc 9 start extra\n'), -2)
        self.assertEqual(parse(b'abc 9 unknown\n'), -2)
        self.assertEqual(command_id.value, 5)


class DemandState(C.Structure):
    _fields_ = [(n, C.c_uint64) for n in ['wanted', 'active', 'busy', 'transitions']] + [
        (n, C.c_int32) for n in ['transport', 'binder', 'service']]


TrackingCall = C.CFUNCTYPE(C.c_int, C.c_uint32)
DLL.demandtest_create.argtypes = [TrackingCall]
DLL.demandtest_create.restype = C.c_void_p
DLL.demandtest_want.argtypes = [C.c_void_p, C.c_uint32]
DLL.demandtest_reassert.argtypes = [C.c_void_p]
DLL.demandtest_snapshot.argtypes = [C.c_void_p, C.POINTER(DemandState)]
DLL.demandtest_stop.argtypes = [C.c_void_p]
DLL.demandtest_destroy.argtypes = [C.c_void_p]
DLL.watchdogtest_create.restype = C.c_void_p
DLL.watchdogtest_check.argtypes = [
    C.c_void_p, C.c_uint64, C.c_uint32, C.c_uint32, C.c_uint32,
    C.c_uint64, C.c_uint64, C.c_uint64, C.c_uint32, C.c_uint32]
DLL.watchdogtest_check.restype = C.c_int
DLL.watchdogtest_destroy.argtypes = [C.c_void_p]


class TrackingDemandTests(unittest.TestCase):
    def controller(self, operation):
        callback = TrackingCall(operation)
        handle = DLL.demandtest_create(callback)
        self.addCleanup(lambda: DLL.demandtest_destroy(handle))
        self.callback = callback
        def state():
            result = DemandState()
            DLL.demandtest_snapshot(handle, C.byref(result))
            return result
        return handle, state

    def test_union_demand_has_one_start_and_one_stop(self):
        events = []
        handle, state = self.controller(lambda start: events.append(start) or 0)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1)
        for _ in range(100):
            DLL.demandtest_want(handle, 1)
        self.assertEqual(events, [1])
        DLL.demandtest_want(handle, 0)
        wait(lambda: state().transitions == 2)
        self.assertEqual((state().active, events), (0, [1, 0]))

    def test_cancel_during_cold_start_is_nonblocking_and_releases_lease(self):
        entered, release = threading.Event(), threading.Event()
        events = []
        def operation(start):
            events.append(start)
            if start:
                entered.set()
                release.wait(3)
            return 0
        handle, state = self.controller(operation)
        self.addCleanup(release.set)
        DLL.demandtest_want(handle, 1)
        self.assertTrue(entered.wait(1))
        begin = time.perf_counter()
        DLL.demandtest_want(handle, 0)
        self.assertLess(time.perf_counter() - begin, .1)
        self.assertEqual((state().wanted, state().busy), (0, 1))
        release.set()
        wait(lambda: state().transitions == 2)
        self.assertEqual((state().active, events), (0, [1, 0]))

    def test_failed_start_waits_for_new_demand_instead_of_retry_loop(self):
        events = []
        handle, state = self.controller(lambda start: events.append(start) or -12)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().transitions == 1)
        for _ in range(100):
            DLL.demandtest_want(handle, 1)
        self.assertEqual((state().active, state().transport, events), (0, -12, [1]))
        DLL.demandtest_want(handle, 0)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().transitions == 2)
        DLL.demandtest_stop(handle)
        self.assertEqual(events, [1, 1])

    def test_failed_stop_retries_and_releases_lease(self):
        events = []
        stops = [0]
        def operation(start):
            events.append(start)
            if not start:
                stops[0] += 1
                return -12 if stops[0] == 1 else 0
            return 0
        handle, state = self.controller(operation)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1)
        DLL.demandtest_want(handle, 0)
        wait(lambda: state().transitions == 2)
        self.assertEqual((state().active, state().transport), (1, -12))
        wait(lambda: state().active == 0 and state().transitions == 3, seconds=3.5)
        self.assertEqual(events, [1, 0, 0])

    def test_shutdown_stops_own_active_lease_and_is_idempotent(self):
        events = []
        handle, state = self.controller(lambda start: events.append(start) or 0)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1)
        DLL.demandtest_stop(handle)
        DLL.demandtest_stop(handle)
        self.assertEqual((state().active, events), (0, [1, 0]))

    def test_reassert_recovers_after_sleep_eviction_and_retries_until_awake(self):
        events = []
        sleeping = [False]
        def operation(start):
            events.append(start)
            if start and sleeping[0]:
                sleeping[0] = False
                return -7
            return 0
        handle, state = self.controller(operation)
        DLL.demandtest_reassert(handle)  # Ignored while unwanted.
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1 and state().transitions == 1)
        sleeping[0] = True
        DLL.demandtest_reassert(handle)
        wait(lambda: state().transitions == 2)
        self.assertEqual((state().active, state().transport), (1, -7))
        wait(lambda: state().active == 1 and state().transitions == 3, seconds=3.5)
        DLL.demandtest_stop(handle)
        self.assertEqual((state().active, events), (0, [1, 1, 1, 0]))

    def test_failed_reassert_preserves_lease_for_stop(self):
        events = []
        fail_next = [False]
        def operation(start):
            events.append(start)
            if start and fail_next[0]:
                return -7
            return 0
        handle, state = self.controller(operation)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1 and state().transitions == 1)
        fail_next[0] = True
        DLL.demandtest_reassert(handle)
        wait(lambda: state().transitions == 2)
        self.assertEqual((state().active, state().transport), (1, -7))
        DLL.demandtest_want(handle, 0)
        wait(lambda: state().active == 0 and state().transitions == 3)
        DLL.demandtest_stop(handle)
        self.assertEqual((state().active, events), (0, [1, 1, 0]))

    def test_stop_during_inflight_reassert_still_releases_lease(self):
        entered, release = threading.Event(), threading.Event()
        events = []
        calls = [0]
        def operation(start):
            events.append(start)
            if start:
                calls[0] += 1
                if calls[0] == 2:
                    entered.set()
                    release.wait(3)
            return 0
        handle, state = self.controller(operation)
        self.addCleanup(release.set)
        DLL.demandtest_want(handle, 1)
        wait(lambda: state().active == 1 and state().transitions == 1)
        DLL.demandtest_reassert(handle)
        self.assertTrue(entered.wait(1))
        stopper = threading.Thread(target=lambda: DLL.demandtest_stop(handle))
        stopper.start()
        time.sleep(0.05)
        release.set()
        stopper.join(timeout=3)
        self.assertFalse(stopper.is_alive())
        self.assertEqual((state().active, events), (0, [1, 1, 0]))

    def test_fast_resubscribe_during_cold_start_does_not_duplicate_start(self):
        entered, release = threading.Event(), threading.Event()
        events = []
        def operation(start):
            events.append(start)
            if start:
                entered.set()
                release.wait(3)
            return 0
        handle, state = self.controller(operation)
        self.addCleanup(release.set)
        DLL.demandtest_want(handle, 1)
        self.assertTrue(entered.wait(1))
        DLL.demandtest_want(handle, 0)
        DLL.demandtest_want(handle, 1)
        release.set()
        wait(lambda: state().active == 1 and state().busy == 0)
        time.sleep(0.05)
        DLL.demandtest_stop(handle)
        self.assertEqual((state().active, events), (0, [1, 0]))

    def test_stall_watchdog_modalities(self):
        SEC = 1_000_000_000
        def new_dog():
            w = DLL.watchdogtest_create()
            self.addCleanup(lambda: DLL.watchdogtest_destroy(w))
            return w

        # stock-only + enhanced off: camera5 3-cam calls advance, stock_calls=0 -> never reasserts.
        w = new_dog()
        for i in range(6):
            self.assertEqual(DLL.watchdogtest_check(w, (i + 1) * SEC, 0, 1, 0, i + 1, 0, 0, 0, 1), 0)

        # healthy image + silent stock -> never reasserts.
        w = new_dog()
        for i in range(6):
            self.assertEqual(DLL.watchdogtest_check(w, (i + 1) * SEC, 1, 1, 0, i + 1, 0, 0, 0, 1), 0)

        # eye-only with eye producer active (even if 2-eye mode has camera_calls=0) -> never reasserts.
        w = new_dog()
        for i in range(6):
            self.assertEqual(DLL.watchdogtest_check(w, (i + 1) * SEC, 0, 0, 1, 0, 0, i + 1, 0, 1), 0)
        # eye-only after sleep (both camera_calls and eye_received freeze) -> reasserts after 2s.
        self.assertEqual(DLL.watchdogtest_check(w, 7 * SEC, 0, 0, 1, 0, 0, 6, 0, 1), 0)
        self.assertEqual(DLL.watchdogtest_check(w, 8 * SEC, 0, 0, 1, 0, 0, 6, 0, 1), 1)

        # image + eye in 2-eye bad_length mode (eye_received advances, camera_calls flat) -> reasserts after 2s.
        w = new_dog()
        self.assertEqual(DLL.watchdogtest_check(w, 1 * SEC, 1, 0, 1, 0, 0, 1, 0, 1), 0)
        self.assertEqual(DLL.watchdogtest_check(w, 2 * SEC, 1, 0, 1, 0, 0, 2, 0, 1), 0)
        self.assertEqual(DLL.watchdogtest_check(w, 3 * SEC, 1, 0, 1, 0, 0, 3, 0, 1), 1)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--repeat', type=int, default=1)
    args = parser.parse_args()
    suite = unittest.TestSuite(unittest.defaultTestLoader.loadTestsFromTestCase(cls)
                               for _ in range(args.repeat) for cls in [CameraTests, TrackingDemandTests])
    started = time.perf_counter()
    result = unittest.TextTestRunner(stream=sys.stdout, verbosity=2).run(suite)
    report = {'scope': 'Windows rebuilt C++ callback bridge, independent lane reference, same-core DLL loopback integration',
              'device_access': False, 'tests_run': result.testsRun, 'repeat': args.repeat,
              'passed': result.wasSuccessful(), 'elapsed_s': time.perf_counter() - started,
              'failures': [(str(t), error) for t, error in result.errors + result.failures],
              'observations': OBSERVATIONS}
    (ROOT / 'offline-results.json').write_text(json.dumps(report, indent=2), encoding='utf-8')
    sys.exit(not result.wasSuccessful())
