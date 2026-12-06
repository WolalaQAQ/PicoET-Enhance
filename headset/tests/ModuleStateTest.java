package dev.pico.etenhance;

public final class ModuleStateTest {
    static int checks;
    static void check(boolean condition) { ++checks; if (!condition) throw new AssertionError(); }

    public static void main(String[] args) {
        String sample = "version=1\n"
            + "saved.mode=dual\n"
            + "saved.pupil_gate=1\n"
            + "saved.independent_eyes=1\n"
            + "saved.eye_tracking=1\n"
            + "saved.mouth_tracking=1\n"
            + "saved.eye_hz=60\n"
            + "saved.mouth_hz=45\n"
            + "saved.npu_profile=high_power_saver\n"
            + "runtime.service_ready=1\n"
            + "runtime.phase=ready\n"
            + "runtime.mode=dual\n"
            + "runtime.gate=on\n"
            + "runtime.independent_eyes=1\n"
            + "runtime.eye_tracking=1\n"
            + "runtime.mouth_tracking=1\n"
            + "runtime.eye_hz=60\n"
            + "runtime.mouth_hz=45\n"
            + "runtime.npu_profile=high_power_saver\n"
            + "runtime.client_state=idle\n"
            + "runtime.clients=0\n"
            + "runtime.blocked=0\n";
        ModuleState state = ModuleState.parse(sample);
        check(state.saved.enhanced && state.saved.pupilGate && state.saved.independentEyes && state.saved.eyeTracking && state.saved.mouthTracking);
        check(state.saved.eyeHz == 60 && state.saved.mouthHz == 45);
        check(state.saved.npuProfile.equals("high_power_saver"));
        check(state.runtimeServiceReady && state.runtimeIndependentEyes == 1 && state.runtimeEyeTracking == 1 && state.runtimeMouthTracking == 1);
        check(state.matchesRuntime(state.saved));
        check(!state.matchesRuntime(state.saved.withPupilGate(false)));
        check(!state.matchesRuntime(state.saved.withIndependentEyes(false)));
        check(!state.matchesRuntime(state.saved.withEyeTracking(false)));
        check(!state.matchesRuntime(state.saved.withMouthTracking(false)));
        check(state.saved.matchingPreset().equals("balanced_save"));
        check(ModuleState.Draft.defaults().npuProfile.equals("low_balanced"));
        check(ModuleState.Draft.defaults().matchingPreset().equals("default_perf"));
        check("idle".equals(state.runtimeClientState) && state.runtimeClients == 0 && !state.isBusy() && !state.runtimeBlocked);

        // Power presets preserve all feature switches.
        ModuleState.Draft customFeatures = ModuleState.Draft.defaults().withPupilGate(false).withIndependentEyes(false);
        ModuleState.Draft presetKept = customFeatures.withPreset("balanced_save");
        check(presetKept.enhanced && !presetKept.pupilGate && !presetKept.independentEyes && presetKept.eyeTracking && presetKept.mouthTracking);
        check(presetKept.eyeHz == 60 && presetKept.mouthHz == 45 && presetKept.npuProfile.equals("high_power_saver"));
        check(presetKept.matchingPreset().equals("balanced_save"));
        ModuleState.Draft eyeOnlyPreset = customFeatures.withMouthTracking(false).withPreset("balanced_save");
        check(eyeOnlyPreset.eyeTracking && !eyeOnlyPreset.mouthTracking && eyeOnlyPreset.eyeHz == 60 && eyeOnlyPreset.mouthHz == 45);
        check(eyeOnlyPreset.matchingPreset().equals(""));
        ModuleState.Draft mouthOnlyPreset = customFeatures.withEyeTracking(false).withPreset("balanced_save");
        check(!mouthOnlyPreset.eyeTracking && mouthOnlyPreset.mouthTracking && mouthOnlyPreset.eyeHz == 60 && mouthOnlyPreset.mouthHz == 45);
        check(mouthOnlyPreset.matchingPreset().equals(""));

        // Eye and mouth Hz are completely independent (mouth Hz may exceed eye Hz).
        ModuleState.Draft independentRates = ModuleState.Draft.defaults().withEyeHz(30).withMouthHz(90);
        check(independentRates.eyeHz == 30 && independentRates.mouthHz == 90);
        check(independentRates.withEyeHz(15).mouthHz == 90);

        // Draft format / parse roundtrip.
        String wire = independentRates.withPupilGate(false).withIndependentEyes(false).withEyeTracking(false).withMouthTracking(false).withNpuProfile("low_power_saver").format();
        check(wire.equals("version=1\nmode=dual\npupil_gate=0\nindependent_eyes=0\neye_tracking=0\nmouth_tracking=0\neye_hz=30\nmouth_hz=90\nnpu_profile=low_power_saver\n"));
        check(ModuleState.Draft.parse(wire).equals(independentRates.withPupilGate(false).withIndependentEyes(false).withEyeTracking(false).withMouthTracking(false).withNpuProfile("low_power_saver")));

        // Verify all 9 SNPE 1.61.0.3616 profile codes.
        check(ModuleState.NPU_PROFILES.length == 9);
        check(ModuleState.npuProfileCode("balanced") == 0);
        check(ModuleState.npuProfileCode("high_performance") == 1);
        check(ModuleState.npuProfileCode("power_saver") == 2);
        check(ModuleState.npuProfileCode("system_settings") == 3);
        check(ModuleState.npuProfileCode("sustained_high_performance") == 4);
        check(ModuleState.npuProfileCode("burst") == 5);
        check(ModuleState.npuProfileCode("low_power_saver") == 6);
        check(ModuleState.npuProfileCode("high_power_saver") == 7);
        check(ModuleState.npuProfileCode("low_balanced") == 8);

        // Eye-only mode (mouth_tracking=0, runtime mouth_hz=0) matches runtime.
        ModuleState eyeOnly = ModuleState.parse(sample
            .replace("saved.pupil_gate=1", "saved.pupil_gate=0")
            .replace("saved.independent_eyes=1", "saved.independent_eyes=0")
            .replace("saved.mouth_tracking=1", "saved.mouth_tracking=0")
            .replace("runtime.gate=on", "runtime.gate=off")
            .replace("runtime.independent_eyes=1", "runtime.independent_eyes=0")
            .replace("runtime.mouth_tracking=1", "runtime.mouth_tracking=0")
            .replace("runtime.mouth_hz=45", "runtime.mouth_hz=0"));
        check(eyeOnly.saved.eyeTracking && !eyeOnly.saved.mouthTracking && eyeOnly.saved.mouthHz == 45);
        check(eyeOnly.runtimeEyeTracking == 1 && eyeOnly.runtimeMouthTracking == 0 && eyeOnly.runtimeMouthHz == 0);
        check(eyeOnly.matchesRuntime(eyeOnly.saved));
        check(eyeOnly.matchesApplied(eyeOnly.saved));
        check(!eyeOnly.matchesApplied(eyeOnly.saved.withMouthHz(90))); // disabled channel saved Hz mismatch must fail apply verification
        check(!eyeOnly.matchesRuntime(eyeOnly.saved.withMouthTracking(true)));

        // Mouth-only mode (eye_tracking=0, runtime eye_hz=0, mouth_hz > eye_hz) matches runtime.
        ModuleState mouthOnly = ModuleState.parse(sample
            .replace("saved.eye_tracking=1", "saved.eye_tracking=0")
            .replace("saved.eye_hz=60", "saved.eye_hz=24")
            .replace("saved.mouth_hz=45", "saved.mouth_hz=90")
            .replace("runtime.eye_tracking=1", "runtime.eye_tracking=0")
            .replace("runtime.eye_hz=60", "runtime.eye_hz=0")
            .replace("runtime.mouth_hz=45", "runtime.mouth_hz=90"));
        check(!mouthOnly.saved.eyeTracking && mouthOnly.saved.mouthTracking && mouthOnly.saved.eyeHz == 24 && mouthOnly.saved.mouthHz == 90);
        check(mouthOnly.runtimeEyeTracking == 0 && mouthOnly.runtimeEyeHz == 0 && mouthOnly.runtimeMouthHz == 90);
        check(mouthOnly.matchesRuntime(mouthOnly.saved));
        check(!mouthOnly.matchesRuntime(mouthOnly.saved.withEyeTracking(true)));

        // Both eye and mouth expression inference off (gaze/pupil gate only) matches runtime.
        ModuleState bothOff = ModuleState.parse(sample
            .replace("saved.eye_tracking=1", "saved.eye_tracking=0")
            .replace("saved.mouth_tracking=1", "saved.mouth_tracking=0")
            .replace("runtime.eye_tracking=1", "runtime.eye_tracking=0")
            .replace("runtime.mouth_tracking=1", "runtime.mouth_tracking=0")
            .replace("runtime.eye_hz=60", "runtime.eye_hz=0")
            .replace("runtime.mouth_hz=45", "runtime.mouth_hz=0"));
        check(bothOff.matchesRuntime(bothOff.saved));

        // Off mode with a live Binder-ready stock service matches off draft.
        String offReadySample = "version=1\n"
            + "saved.mode=off\n"
            + "saved.pupil_gate=1\n"
            + "saved.independent_eyes=1\n"
            + "saved.eye_tracking=1\n"
            + "saved.mouth_tracking=1\n"
            + "saved.eye_hz=90\n"
            + "saved.mouth_hz=90\n"
            + "saved.npu_profile=balanced\n"
            + "runtime.service_ready=1\n"
            + "runtime.phase=unmapped\n"
            + "runtime.mode=off\n"
            + "runtime.gate=off\n"
            + "runtime.independent_eyes=unreported\n"
            + "runtime.eye_tracking=unreported\n"
            + "runtime.mouth_tracking=unreported\n"
            + "runtime.eye_hz=unreported\n"
            + "runtime.mouth_hz=unreported\n"
            + "runtime.npu_profile=unreported\n"
            + "runtime.client_state=busy\n"
            + "runtime.clients=1\n"
            + "runtime.blocked=0\n";
        ModuleState offReady = ModuleState.parse(offReadySample);
        check(!offReady.saved.enhanced);
        check(offReady.runtimeEyeHz == -1 && offReady.runtimeMouthHz == -1 && offReady.runtimeIndependentEyes == -1 && offReady.runtimeEyeTracking == -1 && offReady.runtimeMouthTracking == -1);
        check(offReady.runtimeNpuProfile.equals("unreported"));
        check(offReady.isBusy() && offReady.runtimeClients == 1);
        check(offReady.matchesRuntime(offReady.saved));
        check(!offReady.matchesRuntime(ModuleState.Draft.defaults()));

        // Off mode when service is NOT ready must NEVER report synced.
        ModuleState offNotReady = ModuleState.parse(offReadySample
            .replace("runtime.service_ready=1", "runtime.service_ready=0")
            .replace("runtime.client_state=busy", "runtime.client_state=unknown")
            .replace("runtime.clients=1", "runtime.clients=-1"));
        check(!offNotReady.runtimeServiceReady);
        check(!offNotReady.isBusy());
        check(!offNotReady.matchesRuntime(offNotReady.saved));

        // Busy client state without count still marks isBusy().
        ModuleState busyUnknownCount = ModuleState.parse(sample
            .replace("runtime.client_state=idle", "runtime.client_state=busy")
            .replace("runtime.clients=0", "runtime.clients=-1"));
        check(busyUnknownCount.isBusy());

        // Reject invalid status payloads.
        for (String bad : new String[]{
                "version=2\n",
                sample.replace("saved.pupil_gate=1", "saved.pupil_gate=2"),
                sample.replace("saved.independent_eyes=1", "saved.independent_eyes=yes"),
                sample.replace("saved.eye_tracking=1", "saved.eye_tracking=yes"),
                sample.replace("saved.mouth_tracking=1", "saved.mouth_tracking=yes"),
                sample.replace("runtime.independent_eyes=1", "runtime.independent_eyes=2"),
                sample.replace("runtime.eye_tracking=1", "runtime.eye_tracking=2"),
                sample.replace("runtime.mouth_tracking=1", "runtime.mouth_tracking=2"),
                sample.replace("runtime.eye_tracking=1", "runtime.eye_tracking=0"),     // eye_hz=60 while tracking=0
                sample.replace("runtime.eye_hz=60", "runtime.eye_hz=0"),               // eye_hz=0 while tracking=1
                sample.replace("runtime.mouth_tracking=1", "runtime.mouth_tracking=0"), // mouth_hz=45 while tracking=0
                sample.replace("runtime.mouth_hz=45", "runtime.mouth_hz=0"),           // mouth_hz=0 while tracking=1
                sample.replace("saved.eye_hz=60", "saved.eye_hz=0"),
                sample.replace("saved.mouth_hz=45", "saved.mouth_hz=0"),
                sample.replace("saved.mouth_hz=45", "saved.mouth_hz=91"),
                sample.replace("saved.npu_profile=high_power_saver", "saved.npu_profile=unknown"),
                sample.replace("runtime.service_ready=1", "runtime.service_ready=2"),
                sample.replace("runtime.phase=ready", "runtime.phase=mystery"),
                sample.replace("runtime.client_state=idle", "runtime.client_state=other"),
                sample + "saved.mode=off\n",
        }) {
            try { ModuleState.parse(bad); throw new AssertionError(); }
            catch (RuntimeException expected) { ++checks; }
        }

        // Legacy local draft saved before eye_tracking/mouth_tracking existed migrates with both channels enabled.
        ModuleState.Draft migrated = ModuleState.Draft.parse(
            "version=1\nmode=dual\npupil_gate=0\nindependent_eyes=1\neye_hz=60\nmouth_hz=45\nnpu_profile=high_power_saver\n");
        check(migrated.enhanced && !migrated.pupilGate && migrated.independentEyes
            && migrated.eyeTracking && migrated.mouthTracking
            && migrated.eyeHz == 60 && migrated.mouthHz == 45 && migrated.npuProfile.equals("high_power_saver"));
        try {
            ModuleState.Draft.parse(
                "version=1\nmode=dual\npupil_gate=1\nindependent_eyes=1\neye_tracking=1\neye_hz=60\nmouth_hz=45\nnpu_profile=balanced\n");
            throw new AssertionError();
        } catch (RuntimeException expected) { ++checks; }

        System.out.println(checks + " module state checks passed");
    }
}
