package dev.pico.etenhance;

public final class ModuleStateTest {
    static int checks;
    static void check(boolean condition) { ++checks; if (!condition) throw new AssertionError(); }

    public static void main(String[] args) {
        String sample = "version=1\n"
            + "saved.mode=dual\n"
            + "saved.pupil_gate=1\n"
            + "saved.independent_eyes=1\n"
            + "saved.eye_hz=60\n"
            + "saved.mouth_hz=45\n"
            + "saved.npu_profile=high_power_saver\n"
            + "runtime.service_ready=1\n"
            + "runtime.phase=ready\n"
            + "runtime.mode=dual\n"
            + "runtime.gate=on\n"
            + "runtime.independent_eyes=1\n"
            + "runtime.eye_hz=60\n"
            + "runtime.mouth_hz=45\n"
            + "runtime.npu_profile=high_power_saver\n"
            + "runtime.client_state=idle\n"
            + "runtime.clients=0\n"
            + "runtime.blocked=0\n";
        ModuleState state = ModuleState.parse(sample);
        check(state.saved.enhanced && state.saved.pupilGate && state.saved.independentEyes);
        check(state.saved.eyeHz == 60 && state.saved.mouthHz == 45);
        check(state.saved.npuProfile.equals("high_power_saver"));
        check(state.runtimeServiceReady && state.runtimeIndependentEyes == 1);
        check(state.matchesRuntime(state.saved));
        check(!state.matchesRuntime(state.saved.withPupilGate(false)));
        check(!state.matchesRuntime(state.saved.withIndependentEyes(false)));
        check(state.saved.matchingPreset().equals("balanced_save"));
        check(ModuleState.Draft.defaults().npuProfile.equals("low_balanced"));
        check(ModuleState.Draft.defaults().matchingPreset().equals("default_perf"));
        check("idle".equals(state.runtimeClientState) && state.runtimeClients == 0 && !state.isBusy() && !state.runtimeBlocked);

        // Power presets preserve pupilGate and independentEyes switches.
        ModuleState.Draft customFeatures = ModuleState.Draft.defaults().withPupilGate(false).withIndependentEyes(false);
        ModuleState.Draft presetKept = customFeatures.withPreset("balanced_save");
        check(presetKept.enhanced && !presetKept.pupilGate && !presetKept.independentEyes);
        check(presetKept.eyeHz == 60 && presetKept.mouthHz == 45 && presetKept.npuProfile.equals("high_power_saver"));
        check(presetKept.matchingPreset().equals("balanced_save"));

        // Eye Hz reduction automatically clamps mouth Hz.
        ModuleState.Draft clamped = ModuleState.Draft.defaults().withEyeHz(30);
        check(clamped.eyeHz == 30 && clamped.mouthHz == 30);
        check(clamped.withMouthHz(90).mouthHz == 30);

        // Draft format / parse roundtrip.
        String wire = clamped.withPupilGate(false).withIndependentEyes(false).withNpuProfile("low_power_saver").format();
        check(wire.equals("version=1\nmode=dual\npupil_gate=0\nindependent_eyes=0\neye_hz=30\nmouth_hz=30\nnpu_profile=low_power_saver\n"));
        check(ModuleState.Draft.parse(wire).equals(clamped.withPupilGate(false).withIndependentEyes(false).withNpuProfile("low_power_saver")));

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

        // Enhanced mode with pupil_gate=off and independent_eyes=0 matches runtime when reported.
        ModuleState coupledNoGate = ModuleState.parse(sample
            .replace("saved.pupil_gate=1", "saved.pupil_gate=0")
            .replace("saved.independent_eyes=1", "saved.independent_eyes=0")
            .replace("runtime.gate=on", "runtime.gate=off")
            .replace("runtime.independent_eyes=1", "runtime.independent_eyes=0"));
        check(coupledNoGate.matchesRuntime(coupledNoGate.saved));

        // Off mode with a live Binder-ready stock service matches off draft.
        String offReadySample = "version=1\n"
            + "saved.mode=off\n"
            + "saved.pupil_gate=1\n"
            + "saved.independent_eyes=1\n"
            + "saved.eye_hz=90\n"
            + "saved.mouth_hz=90\n"
            + "saved.npu_profile=balanced\n"
            + "runtime.service_ready=1\n"
            + "runtime.phase=unmapped\n"
            + "runtime.mode=off\n"
            + "runtime.gate=off\n"
            + "runtime.independent_eyes=unreported\n"
            + "runtime.eye_hz=unreported\n"
            + "runtime.mouth_hz=unreported\n"
            + "runtime.npu_profile=unreported\n"
            + "runtime.client_state=busy\n"
            + "runtime.clients=1\n"
            + "runtime.blocked=0\n";
        ModuleState offReady = ModuleState.parse(offReadySample);
        check(!offReady.saved.enhanced);
        check(offReady.runtimeEyeHz == -1 && offReady.runtimeMouthHz == -1 && offReady.runtimeIndependentEyes == -1);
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
                sample.replace("runtime.independent_eyes=1", "runtime.independent_eyes=2"),
                sample.replace("saved.eye_hz=60", "saved.eye_hz=0"),
                sample.replace("saved.mouth_hz=45", "saved.mouth_hz=70"),
                sample.replace("saved.npu_profile=high_power_saver", "saved.npu_profile=unknown"),
                sample.replace("runtime.service_ready=1", "runtime.service_ready=2"),
                sample.replace("runtime.phase=ready", "runtime.phase=mystery"),
                sample.replace("runtime.client_state=idle", "runtime.client_state=other"),
                sample + "saved.mode=off\n",
        }) {
            try { ModuleState.parse(bad); throw new AssertionError(); }
            catch (RuntimeException expected) { ++checks; }
        }

        System.out.println(checks + " module state checks passed");
    }
}
