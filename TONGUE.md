# PC End-to-End Whole-Mouth Tracking Guide

English | [简体中文](TONGUE_zh.md)

Use `PicoET-Enhance v2.9.0+` together with [UnifiedPicoModule v0.5.0+](https://github.com/WolalaQAQ/UnifiedPicoModule). It streams the PICO 4 Pro mouth camera over your LAN to the native Windows PC Studio desktop app, runs local 50-channel whole-mouth regression, blends selected channels with headset native output, and feeds VRCFaceTracking (VRCFT).

> [!NOTE]
> **Experimental feature & feedback welcome:** Extended mouth and tongue tracking is still experimental. Cross-person generalization across different face shapes, lip occlusion, and headset fits is not yet confirmed. If the default model does not track your expressions well out of the box, try the built-in guided personal calibration (from the **Whole-mouth model** card into **Capture**) or pure-Rust personal LoRA fine-tuning on the **Train** page. Real-world feedback via [GitHub Issues](https://github.com/WolalaQAQ/PicoET-Enhance/issues) or the community group is warmly welcome—and if you are willing to share a recorded dataset from the **Capture** tab to help improve cross-user generalization, it would be deeply appreciated! (All recordings stay strictly local on your PC unless you choose to share them yourself.)

```text
PICO mouth camera (400×400 grayscale, 90 Hz)
  → standalone headset root daemon (JPEG 95, TCP 45681 / PTJ1)
  → PC Studio (Rust + Tauri v2): decode, whole-mouth ONNX inference, per-channel blending
  → local UDP 45682 / MFR1 → UnifiedPicoModule → VRCFT
```

The headset module also exposes independent left-eye and right-eye streams (default ports: mouth `45681`, left eye `45682`, right eye `45683`, up to 8 concurrent consumers per stream). Other clients can subscribe over PTJ1 or standard HTTP MJPEG using the [LAN camera protocol](CAMERA-PROTOCOL.md). Recorded images, labels, and personal weights stay on your PC.

---

## 1. Prepare PC Studio

PC Studio is a **native Windows desktop application** (`PicoET-PC-Studio.exe`, built with Rust + Tauri v2 using the system Microsoft Edge WebView2 Runtime). **No Python virtual environment is required** to run PC Studio, including live whole-mouth ONNX inference, `PSL1` native mouth merging, `MFR1` VRCFT UDP output, Cymple dual-eye relay, guided recording, image review, or `.npz` local replay.

Choose any of the following launch options:

- **Windows installer (recommended)**: run `PicoET-PC-Studio-Setup-v<version>.exe`. It installs to `%LOCALAPPDATA%\Programs\PicoET PC Studio` and stores settings, captures, and logs under `%LOCALAPPDATA%\PicoET-PC-Studio\user-data\`.
- **Portable ZIP**: extract `picoet-pc-studio-v<version>.zip` and launch `PicoET-PC-Studio\PicoET-PC-Studio.exe`. The archive includes `user-data/.portable` so all settings and captures stay in the local `user-data/` folder beside the executable. When upgrading from an earlier flat portable extraction, replace the old executable and bundled files with the **contents** of `PicoET-PC-Studio/` while keeping your existing `user-data/` folder.
- **Run from source** (requires Rust `>= 1.95` and the system WebView2 Runtime; run from the repository root; pass `PICOET_TRAINING_ROOT=pc-studio` with `--release` if you also want optional local training scripts enabled):

```powershell
cargo run --release --manifest-path pc-studio/src-tauri/Cargo.toml
```

PC Studio runs as a single-instance desktop app with system-tray support and does not open a local HTTP server port (`--version` prints the app version; `--stop` asks a running instance to exit cleanly). The workbench starts idle with **Send expressions to VRCFaceTracking** enabled by default (toggleable live in **Settings**). Closing the window exits cleanly when idle, or hides to the system tray while tracking or eye relay is active.

### Workspace overview

| Page | Purpose |
|---|---|
| **Tracking** | Discover and pick a headset, choose a whole-mouth `.onnx` model, start or stop live tracking and preview, and toggle Cymple dual-eye forwarding |
| **Capture** | Practice with 71 expression guides, record local sessions, and review visible frame labels |
| **Train** | Walk through data preparation and invoke optional local Python training and export tools |
| **Diagnostics** | Switch between **Expression monitor** (live 50-channel meters, pinned cards, side-by-side comparison) and **Connection diagnostics** (rates, latency, providers, queues, and native stream health) |
| **Settings** | Configure VRCFT UDP output, channel-routing presets, One-Euro filtering, inference backend, headset ports, and local `.npz` replay |

The workbench automatically discovers matching headsets on your LAN over UDP `45681`: a single device is selected automatically, or you can pick one from the list when several are present. If your network isolates discovery broadcasts, enter the address and port manually under **Settings → Headset & ports**.

For the default 50-channel model, review the DINOv3 License and choose **Accept license and download default model (22 MB)**. PC Studio downloads the lightweight v2 ONNX file (`pico_mouth50_lite_v2.onnx`, ConvNeXt-Femto @ 256, FP32, zero-BatchNorm), JSON sidecar, and license from Hugging Face (`Wolala/picoet-mouth-models`, tag `mouth50-lite-v2`, with automatic fallback to `hf-mirror.com`), verifies every file against bundled SHA-256 hashes, and saves the model path without changing your routing preset or filter settings. An optional mirror must serve the same three files. To use local files, keep the `.onnx` and same-name `.json` together, then use **Choose file**.

Choose **Personal calibration** to open the guided Capture view (starting live tracking automatically if stopped). You can calibrate all 24 curated model targets in one ~2-minute pass (Tongue, Cheeks & corners, Split lips, and Smile/frown/upper lip) or pick any individual 6-pose group (~35 s) to merge incrementally. Follow the live mouth preview, reference expression images, countdowns, and spoken prompts (15 usable frames per pose, with pause, redo, and skip controls on every non-neutral pose). PC Studio saves the calibrated mappings locally for that model while keeping skipped or uncalibrated channels at their default weights. **Reset this group** clears one group; **Restore all defaults** removes the saved profile.

Under **Settings → Model & inference**, model inference defaults to **45 fps** via a continuous slider and free numeric input (`15–90 fps`, or `0` uncapped; applies live); skipped frames hold the latest real model values without extrapolation while headset native channels keep merging at 90 Hz. You can also select a specific DirectML GPU adapter (such as an integrated GPU to offload work from your gaming GPU) or switch to **CPU** mode with configurable thread count.

### ONNX Runtime DLL & inference backends

**The Windows installer and portable ZIP bundle official `Microsoft.ML.OnnxRuntime.DirectML` (`1.24.4`, `onnxruntime.dll` + `onnxruntime_providers_shared.dll`) and `Microsoft.AI.DirectML` (`1.15.4`, `DirectML.dll`) by default**, so DirectML GPU inference (any DirectX 12 GPU) with CPU fallback works out of the box on Windows 10 and Windows 11 with zero extra downloads (requires the standard Microsoft Visual C++ 2015–2022 Redistributable x64, checked automatically by the installer).

`PicoET-PC-Studio.exe` loads ONNX Runtime dynamically (`ort` `load-dynamic`, ORT C API `>= 1.17`), so you can still swap in CUDA or OpenVINO DLLs without rebuilding, or point `cargo run` from source at a local DLL. PC Studio searches for `onnxruntime.dll` in this order (do not mix DLLs from different ORT builds in the same folder):

1. `ORT_DYLIB_PATH` environment variable (full path to `onnxruntime.dll`)
2. `onnxruntime.dll` placed directly next to `PicoET-PC-Studio.exe` (default in installer & portable ZIP)
3. `../onnxruntime.dll` (parent directory of the executable)
4. Windows dev fallback: `%CONDA_PREFIX%\Lib\site-packages\onnxruntime\capi\onnxruntime.dll`
5. Standard Windows `PATH` / OS DLL loader search

| Backend | Default / override |
|---|---|
| Windows DirectML (bundled by default; DX12 GPUs + CPU fallback) | Official `Microsoft.ML.OnnxRuntime.DirectML 1.24.4` and `Microsoft.AI.DirectML 1.15.4` (`DirectML.dll`) are included beside `PicoET-PC-Studio.exe` |
| CPU only | Select `cpu` in Settings, or replace with an ORT CPU `onnxruntime.dll` |
| NVIDIA CUDA 12 | Replace with CUDA `onnxruntime.dll` + `onnxruntime_providers_shared.dll` + `onnxruntime_providers_cuda.dll` (with CUDA 12 / cuDNN on `PATH`) |
| Intel OpenVINO GPU | Replace with OpenVINO `onnxruntime.dll` + `onnxruntime_providers_shared.dll` + `onnxruntime_providers_openvino.dll` (with OpenVINO runtime on `PATH`) |

Running `package_release.py` from source automatically downloads, SHA-256 verifies, and bundles `Microsoft.ML.OnnxRuntime.DirectML 1.24.4` by default; pass `--ort-dir`, `--ort-dll`, or `--no-ort` to override:

```powershell
python -B -X utf8 pc-studio/package_release.py
# Override with local ORT DLLs: --ort-dir <folder> or --ort-dll <path> (or PICOET_ORT_DIR / PICOET_ORT_DLL)
# Skip bundling ORT: --no-ort
```

When inference device is set to `auto`, the runtime probes **DirectML → CUDA → OpenVINO GPU → CPU** with a first-run check (CUDA uses the standard ONNX Runtime CUDA EP). Choosing a specific device disables automatic fallback. Check **Diagnostics → Connection diagnostics** to see the active provider or any initialization error.

---

## 2. Build and start the headset source

### Normal use (recommended)

After installing this branch's Magisk module and companion app:

1. Close other eye- and face-tracking clients on the headset once before first attachment.
2. Open **PicoET-Enhance → LAN broadcast** on the headset and turn on the master switch (defaults off and remembers your choice; the page displays live status, stream addresses, and client counts). The **Post-processing** tab keeps the original eye/mouth parameter panel.
3. If you want to blend native mouth channels on the PC or save native labels while recording, also turn on **Mouth** under **Result sharing** (`PSL1` records are emitted by the enhancement hook, so keep `PicoET-Enhance` active in enhancement mode rather than stock `off`).

> The LAN TCP streams are unencrypted and unauthenticated. Use them only on a trusted private network and do not expose or forward these ports externally.

### Building from source and standalone diagnostics

The `device.py` workflow below is for developer testing; do not run it alongside the module-managed camera service. It targets a rooted PICO 4 Pro running PICO OS 5.13.7 and requires Android NDK `26.1.10909125`, CMake `3.22.1`, and Ninja (`libjpeg-turbo 3.1.2` is fetched and built statically; pass `--jpeg-source` for an offline checkout).

```powershell
python camera-source/build.py android --ndk <NDK-directory> --cmake <cmake-path> --ninja <ninja-path>
```

Build outputs appear in `camera-source/build-android/`: `picoet-inject`, `libpicoet_camera_jpeg.so`, `libptj_source.so`, `ptj_ipc_daemon`, and the module controller `picoet-camera`. When exact stock-label association is needed, build the `picoet_hook` target as well (`camera-source/build-android/hook/libpicoet_hook.so`) and deploy it together with the camera binaries. Eye-result subscriptions are documented in [PSE1 eye expression results](CAMERA-PROTOCOL.md#eye-expression-results-pse1).

Close all headset eye/face clients before the first injection, then run with your device's ADB serial (pass `--adb <path>` if ADB is not on PATH):

```powershell
python camera-source/device.py start  --serial <serial> --state pc-studio/user-data/source-session.json
python camera-source/device.py status --serial <serial> --state pc-studio/user-data/source-session.json
python camera-source/device.py stop   --serial <serial> --state pc-studio/user-data/source-session.json
```

Keep the `--state` file across `status`, `stop`, and subsequent `start` calls within the same service lifetime; use a new state file after a service restart or headset reboot. On Android, tracking leases are acquired on demand, and unsubscribed camera lanes are neither copied nor encoded.

---

## 3. Run end to end

1. Install [UnifiedPicoModule v0.5.0+](https://github.com/WolalaQAQ/UnifiedPicoModule/releases) following the [UnifiedPicoModule receiver guide](https://github.com/WolalaQAQ/UnifiedPicoModule/blob/main/TONGUE.md).
2. Start your normal PICO face-tracking client (such as PicoFacialBridge) and let VRCFT assign face output to PICO.
3. In PC Studio, choose your headset and whole-mouth `.onnx` model, then click **Start tracking**. Expressions forward to VRCFaceTracking automatically on local UDP `45682` (you can toggle **Send expressions to VRCFaceTracking** live under **Settings** at any time).
4. Watch the live feed on **Tracking** and verify channel response and latency on **Diagnostics**.

While `UnifiedPicoModule` receives active `MFR1` frames on UDP `45682`, it writes the channels enabled in `valid_mask`. When all 33 native mouth channels are covered, it lowers Bridge's face demand to eye-only (`PXR_SUB` mask `3 → 1`) without interrupting eye tracking. If a model covers only a subset (such as a tongue-only personal model) or headset `PSL1` is temporarily unavailable, uncovered channels stay `valid_mask=0` and Bridge keeps native face tracking active (`mask=3`) so jaw and lip shapes do not drop to zero; channels explicitly set to **Off** (`off`) are emitted as `valid_mask=1, value=0.0`. Stopping or expiring restores direct Bridge tracking. When running a Cymple-mouth / PICO-eyes setup, simply leave mouth tracking stopped (you can still enable the built-in Cymple eye relay when forwarding eye cameras to Cymple).

### Channel routing presets

Pick a preset under **Settings → Channel routing presets** (`mouth_mode`). Saving applies routing live without stopping camera tracking or restarting VRCFT:

| Preset | Native targets | Model targets | Behavior |
|---|---:|---:|---|
| **Curated hybrid** (`curated`, default) | 22 | 24 | Headset native `final33` drives 22 stable mouth shapes; the model drives missing, merged-only, and severe-crosstalk targets |
| **Full native hybrid** (`hybrid`) | 37 | 9 | All 37 headset-supported targets prefer native output; the 9 missing targets use the model |
| **Model only** (`model_only`) | 0 | 46 | All 46 morph targets come from the PC model without opening the headset `LABELS` stream |

The 24 model-driven targets in **Curated hybrid** (`curated`) are:
- **9 missing in native**: `TongueLeft`, `TongueRight`, `TongueUp`, `TongueDown`, `TongueRoll`, `CheekSuckLeft`, `CheekSuckRight`, `MouthTightenerLeft`, `MouthTightenerRight`
- **8 merged-only in native**: `CheekPuffLeft`, `CheekPuffRight`, `MouthUpperLeft`, `MouthUpperRight`, `MouthLowerLeft`, `MouthLowerRight`, `LipFunnelUpper`, `LipFunnelLower`
- **7 tongue-sync and severe native-crosstalk targets**: `TongueOut`, `MouthSmileL`, `MouthSmileR`, `MouthFrownL`, `MouthFrownR`, `MouthUpperUpL`, `MouthUpperUpR`

All three presets edit the same **Adjust source per morph target** table below (46 targets across 6 anatomical groups: 29 direct native controls, 8 subdivided controls split from aggregate headset slots, and 9 pure extensions switchable between `model` and `off`). Changing any individual target switches the badge to `custom`, and a single shared `PSL1` stream opens whenever at least one target uses native output.

### Filtering and settings

**Settings → Filtering & smoothing** exposes standard One-Euro filter controls and result expiry (`stale_ms`) that apply live on save:

| Control | Config key | Default | Effect |
|---|---|---:|---|
| Enable One-Euro filter | `filter_enabled` | On | Master toggle |
| Min cutoff frequency (Hz) | `filter_min_cutoff` | `8.0` | Lower steadies resting jitter; higher responds faster to subtle motion |
| Speed coefficient (beta) | `filter_beta` | `4.0` | Higher reduces lag during fast speech and rapid motion |
| Derivative cutoff (Hz) | `filter_d_cutoff` | `1.0` | Smooths velocity estimation to damp spikes |
| Result expiry (ms) | `stale_ms` | `350` | Resets stale outputs and filter state when frames stall longer than this threshold |

Filtering runs per valid model channel using actual `mouth_sensor_ns` intervals **before** native channels are merged in—native `stock` channels pass headset `final33` through directly without double filtering. Filter state resets on new sessions, model changes, invalid outputs, mask changes, or gaps longer than `stale_ms`. Existing configs using `smoothing_ms` map cleanly (`min_cutoff = 1000 / (2π × smoothing_ms)` Hz; `0` disables filtering). Logs record pre-filter `raw_values`/`raw_channels`, filtered outputs, and publication timestamps.

Other settings are grouped into two sections:
- **Settings → Model & inference**: model path, inference rate (`15–90 fps` continuous slider / numeric input or `0` uncapped, default `45 fps`), inference device, DirectML GPU adapter, CPU threads, and preview rate. Inference rate and preview rate apply live; changing model path, device, GPU adapter, or CPU threads stops the current run when saved.
- **Settings → Headset & ports**: manual headset address, video port, and local UDP port. Saving changes stops the current run.

### Diagnostics and monitoring

- **Diagnostics → Expression monitor**: polls all 50 channels at 30 Hz with pinnable top cards, anatomical region/source/active filters, a **Freeze** toggle, and an optional **Compare native & model** view that marks merged headset slots and omits native columns where PICO stock has no channel.
- **Diagnostics → Connection diagnostics**: shows receive/inference rates, model and end-to-end latency (P50 / P95), active execution providers, queue/drop counters, `PSL1` native stream status, and error details.

---

## 4. Recording and training a personal model

### Guided recording and review

Open **Capture** to practice poses with the reference images and animations before connecting a headset (front views mirror your face so the left side is your own left; side views show lip and jaw depth). Pick a **Capture preset** and expand **Actions in order** to preview the sequence:

| Capture preset | Steps | Coverage |
|---|---:|---|
| Mouth basics | 12 | Relaxation, opening/closing, left/right smiles, pucker, funnel, cheeks, jaw shifts, tongue extension, relaxation |
| Tongue movements | 11 | Relaxation, short/medium/full extension, left/right/up/down, side roll, tip-curl contrast, relaxation |
| Independent lip movements | 13 | Relaxation, upper/lower horizontal shifts, inward rolls, upper/lower funnels, pucker, left/right presses, relaxation |
| Complete guide (default) | 71 | All 50 named controls, combinations, three tongue lengths, tongue-in-mouth poses, speech, and tip-curl contrast |

Select your headset, preset, and **Step advance** mode, tick the consent box, and click **Start recording**:
- **Automatic**: defaults to 7 seconds of preparation per step (adjustable from 3 to 30 seconds), times the hold, and advances automatically. Keep the demonstration visible during timed steps.
- **Manual**: click **Start holding** when ready, then **Finish holding** and **Confirm action done**.
- **Flexible navigation**: use **Previous step**, **Next step**, **Go to step**, **Skip**, or **Pause** anytime, or untick **Guide me step by step** for free recording. If a session stops early or disconnects, click **Continue last recording** after saving to capture the remaining steps into a new segment.
- **Saving native labels**: under **Capture → More recording options**, keep **Receive headset mouth results** ticked (with **Mouth** enabled under **Result sharing** on the headset), or untick it for image-only recording.

To capture variation across headset fits, take the headset off, refit it, and record another session—ideally on another day. Afterwards, open **Capture → Review recorded images** to inspect frames, enter visible controls as JSON (omitted controls stay unlabeled rather than zero), and mark unclear or blocked frames as *Uncertain*, *Occluded*, or *No mouth*.

The demonstration pack renders close-ups of the [Unity-Movement HighFidelity character](https://github.com/oculus-samples/Unity-Movement/tree/v71.0.0/Samples~/BodyTrackingSamples/HighFidelity) across all 71 stages (70 animations, 25 side views): 48 stages use the original morph targets and corrective rules, and 23 add guide controls on the original mesh for tongue and independent upper/lower lip movements.

### Optional offline PyTorch training (`face_train.py`)

Offline PyTorch training is an **optional Python tool**—you only need Python if you want to train or export your own personal models. Create a training environment with `pc-studio/requirements-training.txt` (install CUDA-enabled PyTorch wheels first if you want GPU training):

```powershell
python -m venv pc-studio/.venv
pc-studio/.venv/Scripts/python.exe -m pip install -r pc-studio/requirements-training.txt
pc-studio/.venv/Scripts/python.exe pc-studio/face_train.py --help
```

Local training runs either directly from the CLI or through the PC Studio **Train** page form (both share the same parameters). Launching training from the **Train** page requires a repository source checkout (or placing `face_train.py` and its training modules beside `PicoET-PC-Studio.exe`) together with a Python training venv; PC Studio resolves the Python interpreter in order: `PICOET_PYTHON` environment variable → `pc-studio/.venv/Scripts/python.exe` → `python` on `PATH`.

Typical pipeline order:

1. `split`: freeze a grouped split from reviewed recordings (`--group-by session` for one person or `person` across subjects; use at least three independent groups for train, validation, and sealed test).
2. `teacher-train` and `student-baseline`: fine-tune a local DINO teacher (`--tune frozen` first, then optionally continue via `--initial` with `--tune last-two`), alongside a directly supervised student baseline.
3. `validate-candidate`: compare the teacher against the baseline student and emit a validation approval report.
4. `predict-pseudo`: generate teacher soft labels for the training split only using the approved teacher report.
5. `student-distill` / `local-adapt`: train the personal student from reviewed labels and soft labels (reviewed labels override conflicting weak or teacher targets).
6. `evaluate` and `export`: evaluate the final student and export a new `.onnx` / `.json` pair (pass `--approval <report.json>` to enable validated output bits), then select the exported ONNX in PC Studio.

Key training options:
- **Teacher backbone** (`--teacher-backbone`): defaults to DINOv2 ViT-B/14-reg (392×392). Also supports `dinov3` (ViT-B/16), `dinov3-large` (ViT-L/16), and `dinov3-huge` (ViT-H+/16) at full 400×400 resolution using local source and checkpoints (see the [DINOv3 License](https://github.com/facebookresearch/dinov3/blob/main/LICENSE.md)).
- **Student input & learning rates**: MobileNetV3-small defaults to 160×160 (`--student-input 224` enables higher resolution); default head learning rates are `1e-4` for teachers and `1e-3` for students.
- **Loss & augmentation**: defaults to masked MSE with no augmentation; `--loss huber` enables Smooth L1 (β=0.1) and `--augmentation mild` adds small shifts, rotations, exposure/gamma jitter, and noise without horizontal flipping.

### Full-resolution continuous training pipeline (`mouth50_trainer`)

For full 400×400 50-channel continuous regression—using the spatial-pyramid student (`VFTStudent50`), de-binarized continuous loss (`debinarized_continuous_loss`), 5-TTA confidence-weighted soft distillation, IR physical domain augmentation, and optional causal GRU-256 temporal fine-tuning—use the standalone offline Python package under `pc-studio/mouth50_trainer/`:

```powershell
pc-studio/.venv/Scripts/python.exe pc-studio/mouth50_trainer/pipeline.py --help
```

The pipeline exposes four stages (pass local backbone source and weights via `--dino-repo`, `--dino-weights`, and `--mnv3-weights`, or set `MOUTH50_DINO_REPO`, `MOUTH50_DINO_WEIGHTS`, and `MOUTH50_MNV3_WEIGHTS`):

| Stage | Purpose |
|---|---|
| `teacher` | Fine-tune the DINOv3-L teacher with a 12-query spatial attention head and `debinarized_continuous_loss` |
| `kd` | Generate 5-TTA soft targets and continuous confidence weights (supports `--resume`) |
| `student` | Distill a single-frame `VFTStudent50` (`small@384 pyramid roi=400` by default) with cosine restarts, EMA, and ONNX export |
| `temporal` | Optional: fine-tune a stateful `StatefulGRUStudent50` on contiguous clips and export ONNX with `h_in`/`h_out` |

Pass `--data-dir` (containing `vft50_train.jsonl` and `vft50_val71.jsonl`) and `--out-dir` to each stage. Exported `.onnx` / `.json` pairs match the PC Studio manifest contract and default to `valid_mask: 0` until validated.

### Local replay

Use **Settings → Replay a saved recording** to test offline with a local `.npz` file containing `images[N, 400, 400]` (uint8), `seq[N]`, and `times[N, 3]` (source nanoseconds), plus optional `vendor_ns` and `raw_identity`. Stop replay before starting a live recording.

---

## 5. Model contract and offline verification

### Whole-mouth model contract

- **Channel order (`pico-mouth50-v1`)**: defined in `pc-studio/src-tauri/src/face_schema.rs` (mirrored in `pc-studio/face_schema.py` for offline training)—MouthLink's original 44 controls followed by 4 independent upper/lower lip horizontal controls and 2 upper/lower Funnel controls.
- **Adjacent `.json` manifest**: declares `schema`, `channels`, input `width`/`height`, `trained_channels`, `validated_channels`, and `valid_mask`. The runtime enforces `valid_mask`; exports without `--approval` produce a zero-mask candidate.
- **Preprocessing & temporal models**: full 400×400 grayscale images are resized using an exact Rust port of Pillow's 22-bit fixed-point `BILINEAR` filter (`pc-studio/src-tauri/src/face_model.rs`) and divided by `255` (no horizontal flip; normalization lives inside the model). Alongside standard single-frame ONNX (`frame → blendshapes`), the runtime supports stateful ONNX models exposing a `[1, H]` hidden-state pair (`h_in` / `h_out`), resetting state on new sessions, model changes, invalid outputs, or gaps exceeding `stale_ms`.
- **Wire output**: `MFR1` sends continuous `[0, 1]` values directly with a per-field validity mask.

### Offline verification

Run the PC Studio Rust backend tests and bilingual UI regression suite (requires Rust `>= 1.95`, Node.js, and system Python; no virtual environment required):

```powershell
python -B -X utf8 pc-studio/check.py
```

Build and smoke-package the release binary locally (omit `--skip-installer` if Inno Setup 6 is installed; official DirectML ORT 1.24.4 is bundled by default—pass `--ort-dir <dir>` / `--ort-dll <path>` to override or `--no-ort` to skip):

```powershell
cargo test --locked --manifest-path pc-studio/src-tauri/Cargo.toml
python -B -X utf8 pc-studio/package_release.py --skip-installer
```

Run synthetic native host tests for `camera-source` from an x64 Visual Studio developer shell (or pass `--vcvars <vcvars64.bat>`; does not use ADB):

```powershell
python camera-source/build.py host --cmake <cmake-path> --ninja <ninja-path>
python camera-source/checks/test_ipc.py
python camera-source/checks/test_borrowed.py
python camera-source/checks/test_camera.py
python camera-source/checks/test_device.py
```

---

## Credits and notices

- The camera and PC pipeline started from [@Rulez777](https://github.com/Rulez777)'s [PR #4](https://github.com/WolalaQAQ/PicoET-Enhance/pull/4) (reviewed at `f5f7894c6b30a86fd4699d721f966b6a01861443`).
- The whole-mouth regression contract, Pillow preprocessing, and source-paired label design draw on [@UndefinedSignal](https://github.com/UndefinedSignal)'s [issue #5](https://github.com/WolalaQAQ/PicoET-Enhance/issues/5) and MIT-licensed [MouthLink](https://github.com/UndefinedSignal/MouthLink) (reviewed at `39e091f4191d2ea1ad8536120924cdf61949dae2`).
- Asset and third-party license notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
