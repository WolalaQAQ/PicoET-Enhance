package dev.pico.etenhance;

import java.util.*;

/** Actual module runtime status and editable draft for mode, features, tracking rates, and NPU profile. */
final class ModuleState {
    static final int MIN_HZ = 1;
    static final int MAX_HZ = 90;
    static final int DEFAULT_EYE_HZ = 90;
    static final int DEFAULT_MOUTH_HZ = 90;
    static final String DEFAULT_NPU_PROFILE = "low_balanced";
    static final String STOCK_NPU_PROFILE = "low_power_saver";
    static final int[] QUICK_RATES = {24, 45, 60, 72, 90};
    static final String[] PRESETS = {"default_perf", "balanced_save", "stock_save"};

    // Ordered from lowest power to highest performance, with system_settings last.
    // Verified against PICO OS 5.13.7 libSNPE.so (1.61.0.3616) PerformanceProfile_t.
    static final String[] NPU_PROFILES = {
        "low_power_saver",
        "power_saver",
        "high_power_saver",
        "low_balanced",
        "balanced",
        "high_performance",
        "sustained_high_performance",
        "burst",
        "system_settings",
    };

    private static final Map<String, Integer> PROFILE_CODES = new LinkedHashMap<>();
    static {
        PROFILE_CODES.put("balanced", 0);
        PROFILE_CODES.put("high_performance", 1);
        PROFILE_CODES.put("power_saver", 2);
        PROFILE_CODES.put("system_settings", 3);
        PROFILE_CODES.put("sustained_high_performance", 4);
        PROFILE_CODES.put("burst", 5);
        PROFILE_CODES.put("low_power_saver", 6);
        PROFILE_CODES.put("high_power_saver", 7);
        PROFILE_CODES.put("low_balanced", 8);
    }

    static boolean validNpuProfile(String name) {
        return name != null && PROFILE_CODES.containsKey(name);
    }

    static int npuProfileCode(String name) {
        Integer code = PROFILE_CODES.get(name);
        return code == null ? -1 : code;
    }

    static String npuProfileFromToken(String token) {
        if (token == null) return null;
        String trimmed = token.trim();
        if (PROFILE_CODES.containsKey(trimmed)) return trimmed;
        if (trimmed.length() == 1 && trimmed.charAt(0) >= '0' && trimmed.charAt(0) <= '8') {
            int code = trimmed.charAt(0) - '0';
            for (Map.Entry<String, Integer> entry : PROFILE_CODES.entrySet()) {
                if (entry.getValue() == code) return entry.getKey();
            }
        }
        return null;
    }

    static final class Draft {
        final boolean enhanced;
        final boolean pupilGate;
        final boolean independentEyes;
        final boolean eyeTracking;
        final boolean mouthTracking;
        final int eyeHz;
        final int mouthHz;
        final String npuProfile;

        Draft(boolean enhanced, boolean pupilGate, boolean independentEyes,
              boolean eyeTracking, boolean mouthTracking,
              int eyeHz, int mouthHz, String npuProfile) {
            if (!validNpuProfile(npuProfile)) throw new IllegalArgumentException("Invalid NPU profile: " + npuProfile);
            int clampedEye = Math.max(MIN_HZ, Math.min(MAX_HZ, eyeHz));
            int clampedMouth = Math.max(MIN_HZ, Math.min(MAX_HZ, mouthHz));
            this.enhanced = enhanced;
            this.pupilGate = pupilGate;
            this.independentEyes = independentEyes;
            this.eyeTracking = eyeTracking;
            this.mouthTracking = mouthTracking;
            this.eyeHz = clampedEye;
            this.mouthHz = clampedMouth;
            this.npuProfile = npuProfile;
        }

        static Draft defaults() {
            return new Draft(true, true, true, true, true, DEFAULT_EYE_HZ, DEFAULT_MOUTH_HZ, DEFAULT_NPU_PROFILE);
        }

        static Draft preset(String id) {
            switch (id) {
                case "default_perf": return new Draft(true, true, true, true, true, 90, 90, "low_balanced");
                case "balanced_save": return new Draft(true, true, true, true, true, 60, 45, "high_power_saver");
                case "stock_save": return new Draft(true, true, true, true, true, 24, 24, "low_power_saver");
                default: throw new IllegalArgumentException("Unknown preset: " + id);
            }
        }

        /** Apply a power/rate preset while keeping the user's feature switches intact. */
        Draft withPreset(String id) {
            Draft base = preset(id);
            return new Draft(true, pupilGate, independentEyes, eyeTracking, mouthTracking, base.eyeHz, base.mouthHz, base.npuProfile);
        }

        String matchingPreset() {
            if (!enhanced || !eyeTracking || !mouthTracking) return "";
            for (String id : PRESETS) {
                Draft p = preset(id);
                if (eyeHz == p.eyeHz && mouthHz == p.mouthHz && npuProfile.equals(p.npuProfile)) return id;
            }
            return "";
        }

        Draft withEnhanced(boolean value) { return new Draft(value, pupilGate, independentEyes, eyeTracking, mouthTracking, eyeHz, mouthHz, npuProfile); }
        Draft withPupilGate(boolean value) { return new Draft(enhanced, value, independentEyes, eyeTracking, mouthTracking, eyeHz, mouthHz, npuProfile); }
        Draft withIndependentEyes(boolean value) { return new Draft(enhanced, pupilGate, value, eyeTracking, mouthTracking, eyeHz, mouthHz, npuProfile); }
        Draft withEyeTracking(boolean value) { return new Draft(enhanced, pupilGate, independentEyes, value, mouthTracking, eyeHz, mouthHz, npuProfile); }
        Draft withMouthTracking(boolean value) { return new Draft(enhanced, pupilGate, independentEyes, eyeTracking, value, eyeHz, mouthHz, npuProfile); }
        Draft withEyeHz(int value) { return new Draft(enhanced, pupilGate, independentEyes, eyeTracking, mouthTracking, value, mouthHz, npuProfile); }
        Draft withMouthHz(int value) { return new Draft(enhanced, pupilGate, independentEyes, eyeTracking, mouthTracking, eyeHz, value, npuProfile); }
        Draft withNpuProfile(String value) { return new Draft(enhanced, pupilGate, independentEyes, eyeTracking, mouthTracking, eyeHz, mouthHz, value); }

        String format() {
            return "version=1\nmode=" + (enhanced ? "dual" : "off")
                + "\npupil_gate=" + (pupilGate ? 1 : 0)
                + "\nindependent_eyes=" + (independentEyes ? 1 : 0)
                + "\neye_tracking=" + (eyeTracking ? 1 : 0)
                + "\nmouth_tracking=" + (mouthTracking ? 1 : 0)
                + "\neye_hz=" + eyeHz
                + "\nmouth_hz=" + mouthHz
                + "\nnpu_profile=" + npuProfile + "\n";
        }

        static Draft parse(String text) {
            Map<String, String> values = parsePairs(text);
            if (!"1".equals(values.get("version"))) throw new IllegalArgumentException("Unsupported draft version");
            String mode = values.get("mode");
            if (!"dual".equals(mode) && !"off".equals(mode)) throw new IllegalArgumentException("Invalid draft mode");
            boolean pupil = parseBit(values.get("pupil_gate"), "pupil_gate");
            boolean indep = parseBit(values.get("independent_eyes"), "independent_eyes");
            // Migrate legacy local drafts saved before eye_tracking/mouth_tracking existed (both absent -> both on).
            boolean hasEye = values.containsKey("eye_tracking");
            boolean hasMouth = values.containsKey("mouth_tracking");
            boolean eyeTrack;
            boolean mouthTrack;
            if (!hasEye && !hasMouth) {
                eyeTrack = true;
                mouthTrack = true;
            } else {
                eyeTrack = parseBit(values.get("eye_tracking"), "eye_tracking");
                mouthTrack = parseBit(values.get("mouth_tracking"), "mouth_tracking");
            }
            int eye = parseHz(values.get("eye_hz"));
            int mouth = parseHz(values.get("mouth_hz"));
            String profile = npuProfileFromToken(values.get("npu_profile"));
            if (profile == null) throw new IllegalArgumentException("Invalid draft NPU profile");
            return new Draft("dual".equals(mode), pupil, indep, eyeTrack, mouthTrack, eye, mouth, profile);
        }

        @Override public boolean equals(Object other) {
            if (!(other instanceof Draft)) return false;
            Draft d = (Draft) other;
            return enhanced == d.enhanced && pupilGate == d.pupilGate && independentEyes == d.independentEyes
                && eyeTracking == d.eyeTracking && mouthTracking == d.mouthTracking
                && eyeHz == d.eyeHz && mouthHz == d.mouthHz && npuProfile.equals(d.npuProfile);
        }

        @Override public int hashCode() {
            return Objects.hash(enhanced, pupilGate, independentEyes, eyeTracking, mouthTracking, eyeHz, mouthHz, npuProfile);
        }
    }

    final Draft saved;
    final boolean runtimeServiceReady;
    final String runtimePhase;
    final String runtimeMode;
    final String runtimeGate;
    final int runtimeIndependentEyes; // 1=on, 0=off, -1=unreported
    final int runtimeEyeTracking;     // 1=on, 0=off, -1=unreported
    final int runtimeMouthTracking;   // 1=on, 0=off, -1=unreported
    final int runtimeEyeHz;           // 0=off, 1..90=on, -1=unreported
    final int runtimeMouthHz;         // 0=off, 1..90=on, -1=unreported
    final String runtimeNpuProfile;
    final String runtimeClientState;
    final int runtimeClients;
    final boolean runtimeBlocked;

    private ModuleState(Draft saved, boolean runtimeServiceReady, String runtimePhase, String runtimeMode,
                        String runtimeGate, int runtimeIndependentEyes, int runtimeEyeTracking, int runtimeMouthTracking,
                        int runtimeEyeHz, int runtimeMouthHz,
                        String runtimeNpuProfile, String runtimeClientState, int runtimeClients, boolean runtimeBlocked) {
        this.saved = saved;
        this.runtimeServiceReady = runtimeServiceReady;
        this.runtimePhase = runtimePhase;
        this.runtimeMode = runtimeMode;
        this.runtimeGate = runtimeGate;
        this.runtimeIndependentEyes = runtimeIndependentEyes;
        this.runtimeEyeTracking = runtimeEyeTracking;
        this.runtimeMouthTracking = runtimeMouthTracking;
        this.runtimeEyeHz = runtimeEyeHz;
        this.runtimeMouthHz = runtimeMouthHz;
        this.runtimeNpuProfile = runtimeNpuProfile;
        this.runtimeClientState = runtimeClientState;
        this.runtimeClients = runtimeClients;
        this.runtimeBlocked = runtimeBlocked;
    }

    boolean isBusy() {
        return "busy".equals(runtimeClientState) || runtimeClients > 0;
    }

    boolean matchesApplied(Draft draft) {
        return draft != null && saved.equals(draft) && matchesRuntime(draft);
    }

    boolean matchesRuntime(Draft draft) {
        if (draft == null || !runtimeServiceReady) return false;
        if (!draft.enhanced) {
            return "unmapped".equals(runtimePhase) && "off".equals(runtimeMode) && "off".equals(runtimeGate);
        }
        String expectedGate = draft.pupilGate ? "on" : "off";
        int expectedIndep = draft.independentEyes ? 1 : 0;
        int expectedEyeTracking = draft.eyeTracking ? 1 : 0;
        int expectedMouthTracking = draft.mouthTracking ? 1 : 0;
        int expectedEyeHz = draft.eyeTracking ? draft.eyeHz : 0;
        int expectedMouthHz = draft.mouthTracking ? draft.mouthHz : 0;
        return "ready".equals(runtimePhase) && "dual".equals(runtimeMode) && expectedGate.equals(runtimeGate)
            && runtimeIndependentEyes == expectedIndep
            && runtimeEyeTracking == expectedEyeTracking
            && runtimeMouthTracking == expectedMouthTracking
            && runtimeEyeHz == expectedEyeHz && runtimeMouthHz == expectedMouthHz
            && runtimeNpuProfile.equals(draft.npuProfile);
    }

    static ModuleState parse(String text) {
        Map<String, String> values = parsePairs(text);
        if (!"1".equals(values.get("version"))) throw new IllegalArgumentException("Unsupported module status");
        String savedMode = values.get("saved.mode");
        if (!"dual".equals(savedMode) && !"off".equals(savedMode))
            throw new IllegalArgumentException("Invalid saved mode");
        boolean savedPupil = parseBit(values.get("saved.pupil_gate"), "saved.pupil_gate");
        boolean savedIndep = parseBit(values.get("saved.independent_eyes"), "saved.independent_eyes");
        boolean savedEyeTrack = parseBit(values.get("saved.eye_tracking"), "saved.eye_tracking");
        boolean savedMouthTrack = parseBit(values.get("saved.mouth_tracking"), "saved.mouth_tracking");
        int savedEye = parseHz(values.get("saved.eye_hz"));
        int savedMouth = parseHz(values.get("saved.mouth_hz"));
        String savedNpu = npuProfileFromToken(values.get("saved.npu_profile"));
        if (savedNpu == null) throw new IllegalArgumentException("Invalid saved NPU profile");

        boolean serviceReady = parseBit(values.get("runtime.service_ready"), "service_ready");
        String phase = values.get("runtime.phase");
        if (!Arrays.asList("unmapped", "unreported", "initializing", "pending", "ready", "failed", "unsafe").contains(phase))
            throw new IllegalArgumentException("Unknown runtime phase");
        String mode = values.get("runtime.mode");
        if (!Arrays.asList("off", "left", "right", "dual").contains(mode))
            throw new IllegalArgumentException("Unknown runtime mode");
        String gate = values.get("runtime.gate");
        if (!"on".equals(gate) && !"off".equals(gate))
            throw new IllegalArgumentException("Unknown runtime gate");
        int runtimeIndep = parseOptionalBit(values.get("runtime.independent_eyes"), "runtime.independent_eyes");
        int runtimeEyeTrack = parseOptionalBit(values.get("runtime.eye_tracking"), "runtime.eye_tracking");
        int runtimeMouthTrack = parseOptionalBit(values.get("runtime.mouth_tracking"), "runtime.mouth_tracking");
        int runtimeEye = parseOptionalRuntimeHz(values.get("runtime.eye_hz"));
        int runtimeMouth = parseOptionalRuntimeHz(values.get("runtime.mouth_hz"));
        if (runtimeEyeTrack == 0 && runtimeEye != 0)
            throw new IllegalArgumentException("Runtime eye rate must be 0 when eye tracking is off");
        if (runtimeEyeTrack == 1 && runtimeEye < MIN_HZ)
            throw new IllegalArgumentException("Runtime eye rate out of range");
        if (runtimeMouthTrack == 0 && runtimeMouth != 0)
            throw new IllegalArgumentException("Runtime mouth rate must be 0 when mouth tracking is off");
        if (runtimeMouthTrack == 1 && runtimeMouth < MIN_HZ)
            throw new IllegalArgumentException("Runtime mouth rate out of range");
        String rawNpu = values.get("runtime.npu_profile");
        String runtimeNpu;
        if ("unreported".equals(rawNpu)) {
            runtimeNpu = "unreported";
        } else {
            runtimeNpu = npuProfileFromToken(rawNpu);
            if (runtimeNpu == null) throw new IllegalArgumentException("Unknown runtime NPU profile");
        }
        String clientState = values.get("runtime.client_state");
        if (!Arrays.asList("idle", "busy", "unknown").contains(clientState))
            throw new IllegalArgumentException("Unknown client state");
        int clients = parseClients(values.get("runtime.clients"));
        boolean blocked = parseBit(values.get("runtime.blocked"), "blocked");
        return new ModuleState(
            new Draft("dual".equals(savedMode), savedPupil, savedIndep, savedEyeTrack, savedMouthTrack, savedEye, savedMouth, savedNpu),
            serviceReady, phase, mode, gate, runtimeIndep, runtimeEyeTrack, runtimeMouthTrack, runtimeEye, runtimeMouth, runtimeNpu,
            clientState, clients, blocked);
    }

    private static Map<String, String> parsePairs(String text) {
        if (text == null) throw new IllegalArgumentException("Empty module response");
        Map<String, String> values = new HashMap<>();
        for (String line : text.split("\n")) {
            String trimmed = line.trim();
            if (trimmed.isEmpty()) continue;
            int split = trimmed.indexOf('=');
            if (split <= 0) throw new IllegalArgumentException("Invalid key-value line");
            String key = trimmed.substring(0, split);
            if (values.put(key, trimmed.substring(split + 1)) != null)
                throw new IllegalArgumentException("Duplicate key: " + key);
        }
        return values;
    }

    private static boolean parseBit(String text, String name) {
        if (!"0".equals(text) && !"1".equals(text)) throw new IllegalArgumentException("Invalid flag: " + name);
        return "1".equals(text);
    }

    private static int parseOptionalBit(String text, String name) {
        if ("unreported".equals(text)) return -1;
        return parseBit(text, name) ? 1 : 0;
    }

    private static int parseHz(String text) {
        if (text == null) throw new IllegalArgumentException("Missing Hz value");
        int value = Integer.parseInt(text);
        if (value < MIN_HZ || value > MAX_HZ) throw new IllegalArgumentException("Hz out of range");
        return value;
    }

    private static int parseOptionalRuntimeHz(String text) {
        if ("unreported".equals(text)) return -1;
        if ("0".equals(text)) return 0;
        return parseHz(text);
    }

    private static int parseClients(String text) {
        if (text == null) throw new IllegalArgumentException("Missing client count");
        int value = Integer.parseInt(text);
        if (value < -1 || value > 1024) throw new IllegalArgumentException("Invalid client count");
        return value;
    }
}
