# Changelog

English | [简体中文](CHANGELOG_zh.md)

## [2.8.4] - 2026-12-06

### Features
- **Independent eye and mouth expression inference switches**: Added dedicated switches for eye expression inference (`/data/local/tmp/picoet-eye-tracking`) and mouth expression inference (`/data/local/tmp/picoet-mouth-tracking`) in the headset companion app's **Module** tab and CLI. Disabling a channel completely skips its SNPE inference and post-processing (`effective_eye_hz=0` or `effective_mouth_hz=0`) while preserving your saved target rate, lowering NPU load and heat—ideal when pairing PICO eye tracking with an external mouth tracker such as Cymple.
- **Decoupled 1–90 Hz eye and mouth scheduling**: Removed the `mouth_hz <= eye_hz` coupling. Eye and mouth expression inference now dispatch independently on their own source clocks, supporting eye-only, mouth-only, or asymmetric rates (such as 30 Hz eyes with 90 Hz mouth) while keeping dual 90/90 Hz on the parallel async mouth-worker path.
- **System Face Tracking guidance when both expression models are off**: When both eye and mouth expression inference are switched off in the companion app, an inline notice reminds you that you can also turn off Face Tracking in PICO system settings to power down the lower face camera without affecting native eye gaze (PicoET-Enhance never modifies system settings directly).
- **Atomic channel-state broadcast for PicoFacialBridge**: `picoet.sh` publishes an atomic `picoet.enhance.state` property (`mode=<off|dual> gate=<off|on> eye=<on|off> mouth=<on|off>`) alongside legacy `picoet.enhance.{mode,gate,eye,mouth}` properties, so `PicoFacialBridge v0.8.2+` can detect disabled expression channels without torn reads—pausing face forwarding when mouth is off while keeping native gaze, real pupil diameter, and standalone gaze running when only eye expressions are off.
- **Safer multi-file configuration writes & panel status sync**: `picoet-config` snapshots all runtime setting files for automatic rollback on partial write failure, and the companion panel migrates legacy drafts while checking both saved and live runtime state before enabling **Apply**.

### Design Rationale
- Evaluating eye and mouth clocks independently avoids unnecessary SNPE runs instead of forcing eye inference whenever mouth inference runs. Checking `cv::Mat` pixel validity directly (`data != nullptr` and `dims >= 2 && rows > 0 && cols > 0`) supports external non-refcounted buffers while keeping refcounted `UMatData` ownership transfer for the parallel mouth worker.
- Publishing all four runtime flags in one `picoet.enhance.state` property prevents rootless readers from observing partially updated properties during mode or channel switches.
- Advising users to toggle PICO's built-in Face Tracking setting instead of mutating `key_ft_enable` from the module keeps uninstall and disable completely clean with no leftover system-setting changes.

### Notes & Caveats
- `versionCode` is `36` (superseding the unpublished `v2.8.3` tag). The payload state report uses schema `5` (`picoet.sh` remains backward compatible with schemas `2`–`4`), and all existing saved settings and post-processing presets are preserved on upgrade.
- Disabling eye expression inference never stops native headset gaze tracking, real pupil diameter, or standalone native gaze. Pair with `PicoFacialBridge v0.8.2+` for full decoupled native-eye and standalone-gaze handling.
- PC Studio carries no functional changes in `v2.8.4`; its version number is bumped in lockstep with the Magisk module.

## [2.8.3] - 2026-12-06

### Features
- **Independent eye and mouth expression inference switches**: Added dedicated switches for eye expression inference (`/data/local/tmp/picoet-eye-tracking`) and mouth expression inference (`/data/local/tmp/picoet-mouth-tracking`) in the headset companion app's **Module** tab and CLI. Disabling a channel completely skips its SNPE inference and post-processing (`effective_eye_hz=0` or `effective_mouth_hz=0`) while preserving your saved target rate, lowering NPU load and heat—particularly useful when pairing PICO eye tracking with an external mouth tracker such as Cymple.
- **Decoupled 1–90 Hz eye and mouth scheduling**: Removed the `mouth_hz <= eye_hz` coupling. Eye and mouth expression inference now dispatch independently on their own source clocks, supporting eye-only, mouth-only, or asymmetric combinations (such as 30 Hz eyes with 90 Hz mouth) while keeping dual 90/90 Hz on the parallel async mouth-worker path.
- **Atomic channel-state broadcast for PicoFacialBridge**: `picoet.sh` now publishes an atomic snapshot property `picoet.enhance.state` (`mode=<off|dual> gate=<off|on> eye=<on|off> mouth=<on|off>`) alongside legacy `picoet.enhance.{mode,gate,eye,mouth}` properties, so `PicoFacialBridge v0.8.1+` can automatically detect disabled channels without torn reads, pause forwarding, and inform the user.
- **Safer multi-file configuration writes & panel status sync**: `picoet-config` now takes a rollback snapshot across all runtime setting files before applying changes, and the companion panel migrates legacy drafts while checking both saved and live runtime state before enabling **Apply**.

### Design Rationale
- Evaluating eye and mouth clocks independently lets the dispatcher skip unnecessary SNPE runs cleanly instead of forcing eye inference whenever mouth inference runs. Checking `cv::Mat` pixel validity directly (`data != nullptr` and `dims >= 2 && rows > 0 && cols > 0`) also supports external non-refcounted image buffers without dropping frames, while keeping refcounted `UMatData` ownership transfer for the parallel mouth worker.
- Publishing all four runtime flags in a single `picoet.enhance.state` property prevents race conditions where a rootless reader observes partially updated properties during mode or channel switches.

### Notes & Caveats
- `versionCode` is `35`. The payload state report advances to schema `5` (`picoet.sh` remains backward compatible with schemas `2`–`4`), and all existing saved settings and post-processing presets are preserved on upgrade.
- Native headset gaze tracking and real pupil diameter remain unaffected when only eye expression inference is turned off in `PicoET-Enhance`; `PicoFacialBridge v0.8.1+` pauses eye forwarding (including standalone gaze) while the eye channel is disabled in `PicoET-Enhance`.
- PC Studio carries no functional changes in `v2.8.3`; its version number is bumped in lockstep with the Magisk module.

## [2.8.2] - 2026-12-03

### Fixed
- **Headset LAN streaming resilience under heavy Wi-Fi load**: Prevented false disconnects during high-bitrate Virtual Desktop streaming (300–500 Mbps). `ptj_ipc_daemon` now monitors kernel send-queue depth (`TIOCOUTQ`), drops superseded frames before writing to a congested socket, expands `SO_SNDBUF` to 256 KB with a 5 s send timeout, offloads `LABELS`/`EYES` writes to a dedicated writer thread, polls closed stock subscribers immediately while preserving healthy incumbents, and holds the tracking lease for a 5 s grace period on disconnects so fast reconnects avoid cold-restarting the headset cameras.
- **PC Studio automatic reconnection & Cymple eye relay hardening**: `Runtime` and `CympleEyeRelay` now automatically reconnect with exponential backoff (0.5–5 s) and cancellable, identity-verified LAN rediscovery (strictly matching session identity without switching to a different headset). Single corrupt JPEG frames no longer terminate the live preview session, `sync_clock` tolerates transient `PING` drops while failing fast on unreachable hosts, and Cymple eye streams coordinate endpoint migration under a shared generation with persistent UDP error recovery.
- **LAN discovery, update checker, tray behavior & portable packaging**: Added directed subnet broadcast per physical network interface with bounded UDP flood protection so headset discovery works reliably alongside VPN TUN routes; hardened the GitHub Releases update checker with SemVer build-metadata handling, HTTPS-only URL validation, 2 MB response caps, and bounded pagination; updated window close to exit cleanly when idle and minimize to the system tray only while preview or Cymple eye relay is active (with main-thread dynamic tray state); and wrapped portable ZIP releases in a top-level `PicoET-PC-Studio/` folder.
- **Warm-dark UI & icon refresh across headset panel and PC Studio**: Unified both the on-headset **PicoET-Enhance** companion app and **PicoET PC Studio** on the warm-dark visual language and updated app icon, and cleared PICO Dock's icon cache during Magisk installation so upgrades display the new icon immediately.

### Notes & Caveats
- `versionCode` is 34. The `PTJIPC5` shared-memory layout, `PTJ1` / `PSL1` / `PSE1` wire protocols, eye/mouth hooks, and companion app settings are unchanged; existing preferences survive upgrades.
- Both the headset Magisk module and PC Studio are updated in `v2.8.2`; update both sides for full Wi-Fi jitter tolerance and automatic reconnect recovery.

## [2.8.1] - 2026-11-30

### Fixed
- **Headset mouth camera recovery across sleep, wake, and mode switches**: Putting the headset on or crossing sleep/wake cycles while PC Studio stays connected no longer leaves the mouth camera black. When the tracking service clears client leases on sleep (`bySleep=1`) or wakes into 2-eye `320000`-byte mode, `ptj_ipc_daemon` detects the stalled 3-camera stream and reasserts the `StartAlgorithm` lease automatically, while preserving `STOP` cleanup if a reassert fails or races with shutdown.
- **External `camera5` reopen handling without permanent `identity_fault`**: Reopening `camera5` outside a daemon-initiated start resets the vendor HAL frame counter to `1` while the hardware sensor clock continues advancing. `CameraBridge` now confirms genuine reopens across two ascending frames (validated against physical frame-period bounds) and advances the shared `capture_epoch` via `ptj_advance_capture_epoch`, instead of permanently stopping video with `identity_fault`. Each frame also binds its `capture_epoch` into `PTJMeta.reserved` so delayed callbacks from a previous epoch cannot poison any stream's deduplication cursor.
- **PC Studio in-session camera restart ordering**: `SourceOrder::accept` now accepts confirmed camera counter resets within the same `session_id` when hardware sensor timestamps advance consistently with physical frame intervals, while continuing to reject out-of-order regressions, high-sequence duplicates, and zero sequence numbers.

### Notes & Caveats
- `versionCode` is 33. The `PTJIPC5` shared-memory layout, `PTJ1` / `PSL1` / `PSE1` wire protocols, eye/mouth hooks, and companion app settings are unchanged; existing preferences survive upgrades.
- Both the headset Magisk module and PC Studio are updated in `v2.8.1`; update both sides to pick up the paired sleep/wake and camera-reopen recovery fixes.

## [2.8.0] - 2026-11-29

### Features
- **On-headset Module Settings tab**: Added a top-level **Module** tab to the rootless **PicoET-Enhance** companion app (`dev.pico.etenhance`) alongside **LAN Broadcast** and **Post-processing**. It shows live `pxreyetrackingservice` readiness, applied mode, active tracking client count, and lets you change module settings without a reboot.
- **Independent feature toggles**:
  - **Real pupil diameter** (`/data/local/tmp/picoet-gate`): Independently enables or disables the service-local `isBusinessDev -> 1` gate while keeping enhancement mode, custom tracking rates, NPU profile, and post-processing active.
  - **Independent left & right eye expressions** (`/data/local/tmp/picoet-independent-eyes`): Independently enables or disables cross-eye decoupling on blink, eye look, eye wide, and brows. Turning it off runs PICO's stock cross-eye blending while retaining custom rates, NPU profile, real pupil diameter, and post-processing.
- **Eye/mouth target frequency & SNPE NPU profile controls**:
  - Adjust eye and mouth target rates (`1–90 Hz`) with quick presets (`24` / `45` / `60` / `72` / `90 Hz`), sliders, `◀` / `▶` fine steps, and tap-to-type exact input (mouth rate automatically capped at eye rate).
  - Select any of the 9 SNPE 1.61.0.3616 `PerformanceProfile_t` levels (`low_power_saver`, `power_saver`, `high_power_saver`, `low_balanced`, `balanced`, `high_performance`, `sustained_high_performance`, `burst`, `system_settings`), persisted in `/data/local/tmp/picoet-npu-profile`.
  - Added three quick presets — **Full rate (default)** (`90 / 90 Hz · Low balanced`), **Balanced battery** (`60 / 45 Hz · High power saver`), and **Stock battery** (`24 / 24 Hz · Low power (stock)`) — that preserve your feature toggle states, plus a **Defaults** reset button.
- **CLI & runtime state schema 4**: Added `picoet-config module-read|module-check|module-write` and `picoet.sh module-status|apply-module`, upgraded the atomic runtime state report to schema 4 (keeping backward compatibility with schema 2 and 3), and isolated mailbox requests into dedicated lanes (`control/`, `control/camera/`, `control/module/`).

### Design Rationale
- **Default NPU profile changed to `low_balanced` (8)**: Disassembly of PICO OS 5.13.7's `/system/lib64/libSNPE.so` (1.61.0.3616) and live `npu_user_driver` logs show that `low_balanced` (8) and `balanced` (0) both map to HTA `NPU_MODE_4`, while `low_balanced` requests a lighter Hexagon DSP power vote. In 2700-frame dual-90 Hz eye/mouth + native ET replay on PICO 4 Pro, `low_balanced` sustained 90.0 Hz with zero drops, matching `balanced` at steady temperature.
- **Balanced battery preset uses `high_power_saver` (7)**: Dropping below `NPU_MODE_4` to `high_power_saver` (`NPU_MODE_3`) pushes p95 frame time to ~15.5 ms — too tight for 90 Hz (where it starves native ET), but comfortably inside 60 Hz (16.67 ms), giving a genuine HTA clock reduction alongside lower tracking rates.
- **Atomic multi-file staging with rollback**: Applying module settings validates all parameters first, stages temporary files in `/data/local/tmp` before atomic rename, and rolls back previous settings if `--save-mode` fails.

### Notes & Caveats
- `versionCode` is 32. Existing saved mode, post-processing, camera, and custom rate files survive upgrades; installs without `/data/local/tmp/picoet-npu-profile` automatically use the new `low_balanced` default.
- Stop **PicoFacialBridge** and any other tracking clients before tapping **Apply**; applying settings restarts `pxreyetrackingservice` cleanly without rebooting the headset.
- PC Studio has no functional changes from `v2.7.0` (version bumped to `2.8.0` to stay aligned with the module release).

## [2.7.0] - 2026-11-27

### Changed
- **PC Studio rewritten in Rust + Tauri v2**: replaced the Python + PyInstaller bundle and local `127.0.0.1:8787` HTTP server / Edge app window with a single native Windows executable (`~4.5 MB`, down from `69` files / `~45 MB`). Camera preview, headset discovery, Cymple dual-eye UDP relay, settings, and update checks now communicate over Tauri v2 binary IPC with zero bound local ports.
- **Native system tray & single-instance lifecycle**: closing the PC Studio window minimizes it to the Windows system tray so Cymple eye forwarding keeps streaming uninterrupted at 90 Hz. Launching the app again or clicking the tray icon restores the existing window cleanly without offline/preview error flashes; exiting via the tray menu, top-bar **Quit**, or `--stop` stops all streams and exits immediately.
- **Installer & portable upgrade polish**: upgrading over legacy Python/PyInstaller `v2.6.x` installs stops any running legacy or Tauri instance, automatically removes old `_internal/` and `pc-studio/` directories, preserves `%LOCALAPPDATA%\PicoET-PC-Studio\user-data\` settings, and checks for the Microsoft Edge WebView2 Runtime. The portable archive includes `user-data/.portable` so portable settings stay next to the executable.
- **Documentation & protocol helpers**: refreshed EN/ZH `README`, `CAMERA-PROTOCOL`, `magisk-picoet-enhance/README`, and `THIRD_PARTY_NOTICES.md` for the Rust + Tauri v2 desktop app; moved standalone Python protocol/discovery helpers for native host tests into `camera-source/checks/protocol_client.py`.

### Notes & Caveats
- `versionCode` is 31. Headset native hooks, tracking, post-processing, companion app behavior, and LAN camera wire protocols (`PTJ1`/`PTC1`/`PSL1`/`PSE1`) are unchanged from `v2.6.2`; existing `v2.6.2` headset installs do not need to be reflashed solely for PC Studio `v2.7.0`.
- PC Studio requires Windows 10/11 (x64) with the Microsoft Edge WebView2 Runtime.

## [2.6.2] - 2026-11-26

### Fixed
- **Headset stream reconnects & blackout prevention**: pass per-frame `capture_epoch` from the camera shim to `ptj_ipc_daemon` so `core.cpp` resets sequence state right when a reopened camera starts a new epoch, and check subscriber/generation before updating `last_seen_seq` so stale tail frames no longer cause blackouts on fast reconnects.
- **Headset Wi-Fi jitter, half-open sockets & single-slot recovery**: raise the daemon's default JPEG/MJPEG write deadline to 1200 ms with a 128 KB send buffer (keeping `LABELS`/`EYES` writes bounded to 100 ms per batch and checking remaining budget before popping records); add Linux `TCP_USER_TIMEOUT` (15 s) alongside TCP keepalive so dead half-open sockets clear promptly; probe and reap closed sockets before rejecting reconnects on `LABELS`, `EYES`, `PAIR`, and full 8-client image slots; replace blocking command/HTTP handshakes with a bounded non-blocking pending list so stalled clients cannot stall `server_loop`; retry `poll()` `EINTR` in `write_all`; and stop all three cores concurrently with tracking release to stay well within the 2 s stop acknowledgement window.
- **Headset late hook binding, tracking lease & service control**: auto-bind `libpicoet_hook.so` stock/eye result sinks on the camera control loop if the main hook attaches after camera startup; retry failed Binder STOP calls every 2 s and refresh dead Binder handles in `TrackingDemand`; make `camera_service` result synchronization idempotent without latching permanent failure on transient wake timeouts; and detect live unattached daemons by PID/start time on stop.
- **PC Studio keepalive detection, post-sleep clock resync & Cymple eye relay**: distinguish local read timeouts from OS TCP keepalive death (`WSAETIMEDOUT` 10060 / `ETIMEDOUT`) in `wire.py` and `stock.py` (`IdleStreamTimeout` / `IdleStockTimeout`) so dead sockets never spin at 100% CPU; immediately re-sync clocks after headset suspend/wake instead of dropping frames as stale for up to 10 s; make `CympleEyeRelay` connections cancellable via `connect_cancellable`, add 0.5–5 s exponential backoff on both `END` and errors, guard `start()`/`stop()` races during discovery, and validate JPEG frames.
- **PC Studio HTTP server, discovery & web UI**: pin static web asset MIME types against Windows registry overrides, enable `daemon_threads`, suppress broken-pipe preview write errors, avoid unbounded headless log buffers, raise discovery verification timeout to 1.0 s, and fix `#preview-camera` snapping back to mouth when stopped, sticky `previewError` placeholders, duplicate relay/top-bar error banners, offline-threshold flicker, and missing Windows socket error messages.

### Notes & Caveats
- `versionCode` is 30. The `PTJIPC5` IPC layout, eye/mouth tracking, post-processing settings, presets, and LAN camera wire protocols are unchanged (`CAMERA-PROTOCOL.md` now documents the `PSL1` wire layout and connection lifecycle rules). Upgrading preserves existing module and companion-app preferences.
- Both the headset Magisk module and PC Studio are updated in `v2.6.2`; updating both is recommended to pick up the paired headset and PC Studio stream-stability fixes.

## [2.6.1] - 2026-11-21

### Fixed
- **Headset LAN camera suspend/wake stability**: keep LAN camera broadcast usable across headset sleep and wake cycles without manual toggling. A brief heartbeat lag during suspend or resume pauses frame submission without permanently latching the channel into `peer_failed`, `picoet-camera reconcile` waits briefly for a live daemon to resume beating instead of writing a persistent `stop_pending` failure, and `ptj_ipc_daemon` checks the tracking service by PID and start time instead of exiting on long idle gaps.
- **Headset idle CPU & flash writes**: reduce idle CPU usage when LAN camera broadcast is enabled with no clients connected. Measured on PICO 4 Pro / PICO OS 5.13.7 while asleep, combined idle usage drops from about 15.8% to about 0.3% (`ptj_ipc_daemon` from about 13.4% to 0.15%, `camera-jpeg-ctl` from about 2.4% to 0.15%), and `ipc-shim-status.json` is now written only on state changes instead of on every stats poll. Active streaming keeps its 90 Hz cadence and wakes immediately on incoming connections or control commands.
- **Headset network, tracking lease & cleanup reliability**: make multicast group membership best-effort so local routers/hotspots without a default gateway no longer block camera startup; allow non-`wlan0` IPv4 interfaces and `adb forward` without requiring `wlan0`; enable TCP keepalive on headset stream sockets so abrupt PC disconnects do not leave stale single-slot result subscriptions; retry failed tracking-lease starts every 2 s while a client stays connected; and clean up retired `/data/local/tmp/picoet-camera/<boot>-*` directories on restart and module uninstall.
- **Companion app & worker recovery**: stop persisting read-only poll requests (`camera-status` / `read`) and auto-clear orphaned pending requests after 15 s when `request.txt` is gone, preventing the app UI from getting permanently locked after a reboot or worker exit. Keep `picoet-panel` supervised inside `service.sh` so late boot or an unexpected exit restarts it automatically.
- **PC Studio Windows discovery, cancellation & resilience**: isolate per-interface `OSError` and Windows UDP ICMP `WinError 10054` during LAN discovery so virtual/VPN adapters (WSL2, Hyper-V, Clash, WireGuard, Tailscale) no longer break headset discovery; make TCP connect and clock-sync stages immediately cancellable so clicking Stop, switching cameras, or quitting the service works promptly even against an offline IP; write config files atomically with fallback to defaults if corrupted; and show an error dialog in the headless Windows build if the listen port is already occupied.

### Design Rationale
- Idle backoff stays strictly on zero-subscriber paths: `ptj_ipc_daemon` uses a 100 ms loop with a 1 s heartbeat window and 5 s status writes, `core.cpp` uses a 200 ms `poll` timeout (waking immediately on new sockets), and `camera-jpeg-ctl` blocks on `inotify` for `camera-control.txt`.
- Non-critical diagnostic file writes (`ipc-daemon-status.json`) and optional multicast joins no longer terminate a healthy video daemon, while strict ownership, nonce, and unacknowledged-stop memory-safety guards remain unchanged.

### Notes & Caveats
- `versionCode` is 29. Eye/mouth tracking, post-processing settings, presets, and the LAN camera protocol are unchanged; upgrading preserves existing module and companion-app preferences.
- Both the headset Magisk module and PC Studio are updated in `v2.6.1`; updating both is recommended to pick up the Windows discovery and stop/shutdown fixes alongside the headset fixes.

## [2.6.0] - 2026-11-20

### Features
- Add LAN broadcast: the headset serves the mouth, left-eye and right-eye cameras as independent streams, announces them by broadcast/multicast, and answers standard HTTP MJPEG clients. The protocol, discovery and result formats are in `CAMERA-PROTOCOL.md`.
- Add a master switch, service status and per-camera addresses and client counts to the companion app. The home screen has two tabs, **LAN broadcast** and **Post-processing**, keeping the complete tuning panel, drafts, presets, language and save/apply behavior unchanged.
- Add two independent, default-off result switches: **Mouth** (PSL1) and **Both eyes** (PSE1, carrying each eye's stages, validity and inference timestamps). Turning one off disconnects only that result stream.
- Add PC Studio (`pc-studio/`), a Windows app for LAN camera forwarding and preview: headset discovery, camera preview switching across mouth, left eye and right eye with MJPEG URLs, a dual-eye relay to Cymple's native UDP input, an in-app GitHub Releases update checker, and windowless app-mode launch with single-instance reuse. Releases attach both a user-scope Windows installer (`PicoET-PC-Studio-Setup-v<version>.exe`) and a standalone portable archive (`picoet-pc-studio-v<version>.zip`).
- Share one native tracking lease for the union of camera and result subscribers, and release it when the last consumer leaves. Serve JPEG and standard MJPEG subscribers with one encode per source frame and independent, bounded latest-frame delivery.

### Design Rationale
- The companion app stays rootless and without network permission. Camera control and tuning use separate mailboxes handled by the same module worker, so navigation cannot overwrite an in-flight request.
- Sharing defaults off and remembers an explicit choice. Closing the app leaves the service available, but cameras run only while clients are subscribed. Turning sharing off drains every stream and reuses the existing ownership, nonce and join acknowledgements, without restarting tracking.
- PC Studio only forwards and previews. It has no model or training dependencies, so it installs in seconds and runs on any Windows PC on the same network.
- The camera sources live in `camera-source/` and the PC app in `pc-studio/`.

### Notes & Caveats
- `versionCode` is 28, above the 2.6.0 development builds used for testing. Update the APK and the module backend together.
- LAN images are unencrypted and unauthenticated; use them on trusted private networks only. Close other eye/face clients once before the first attachment so the adapter can initialize while tracking is idle. Retire any separately started development adapter before using the module switch.
- Processing settings and stock defaults are unchanged.

## [2.5.2] - 2026-11-15

### Features
- Add ◀ / ▶ fine-adjustment buttons beside every numeric slider in the settings app. Each tap changes the draft by the field's fixed step, keeping the value, slider and chart in sync. Precise input remains available.

### Fixed
- Retune Balanced so small widening movements and eye, brow, mouth and tongue actions follow more readily. Keep more smoothing than Responsive, along with blink snapping, rest removal and the lip closure boost. Update both languages in the panel.

### Design Rationale
- Fine arrows use the stored value rather than slider positions, making controller clicks precise even on logarithmic ranges. Balanced trades a little steadiness for quicker small movements; release builds check all eye and mouth channels and verify preset files against native definitions.

### Notes & Caveats
- Stock defaults, Responsive and No processing are unchanged. Saved settings are not replaced automatically; select, save and apply Balanced again to adopt its new values.
- `versionCode` is 23. The settings app keeps the same signing identity and preserves its preferences on update.

## [2.5.1] - 2026-11-15

### Fixed
- After a module upgrade, the system kept showing the settings app's previous version (for example 2.4.2 after installing 2.5.0) and would have ignored any new app components. Android caches the parsed app and judges that cache by the app directory's modification time, which stays fixed under the Magisk mount. Installing the module now deletes the app's entry from `/data/system/package_cache`, so the next boot reads the new APK.

### Notes & Caveats
- `versionCode` is 22. Only the installer changed; the native files, settings app, presets and saved settings behave as in 2.5.0.
- Verified on PICO 4 Pro / PICO OS 5.13.7 with SELinux enforcing: after installing over 2.5.0 and one reboot, the system reported the settings app's current version.

## [2.5.0] - 2026-11-15

### Features
- PICO's stock firmware already postprocesses eye and mouth expressions (stage strengths, brow response and links, Blink endpoints, adaptive/composite/Kalman filters, mouth baseline adaptation, weak-shape compression, the tongue threshold and smoothing), with fixed parameters that could not be changed. 2.5.0 exposes 44 of these parameters as settings whose defaults are the stock values. Settings are stored in `/data/local/tmp/picoet-postprocessing.conf`; without that file, processing is identical to stock.
- Bundle a separate, rootless **PicoET-Enhance** settings app with the module. It appears in the headset application library after installation and reboot, and is removed together with the module after uninstalling and rebooting. The app sends fixed requests from its Android sandbox; the module-owned `picoet-panel` worker carries them out through `picoet-config` and `picoet.sh reload-processing`. Bridge and the PC module need no update and do not manage headset settings.
- Organize the app around 15 movements to check in a mirror, such as blinking, raising the brows, talking and a slight tongue. Each movement page draws the model value against what the avatar receives, lists common symptoms with the slider to move, and shows the settings that shape that movement; the chart recalculates as you drag. All settings lists the 44 values in processing order. Controls are named after their visible effect, accept precise input and can be reset one at a time.
- Offer Simple and Technical wording. Simple describes visible movement, direction and trade-off; Technical adds variables, formulas and the source-interval conversion. Switching changes only the text.
- Provide four presets: **Balanced** (recommended), **Responsive**, **Stock** and **No processing**. Stock uses PICO's original parameters. Balanced lets the brows settle in about 0.2 s instead of about 1 s, keeps fuller jaw movement while talking, shows a slight tongue and weakens the blink/wide-eye brow links, while held expressions stay about as steady as stock. Responsive follows the model within about 0.1 s with half of the smoothing and no brow links. No processing skips this stock postprocessing and outputs bounded model values.
- Separate saving from applying. Saving replaces the file atomically without restarting tracking. Applying restarts the eye service only when no tracking client is connected and enhancement is on. The bottom bar shows whether there are unsaved changes, saved settings waiting to be applied, or settings applied in this session.
- Add the root-shell commands `bin/picoet-config write` and `picoet.sh reload-processing`.

### Design Rationale
- The postprocessing algorithms remain PICO's; this release only makes their parameters configurable. Settings and processing stay on the headset. Source identities, per-eye state, quality/reference logic and final output bounds are unchanged, and default values follow the existing numerical path.
- Privilege stays inside the existing Magisk module rather than the GUI or the forwarding app. The mailbox accepts only fixed action names, checks the caller's UID and uses directory-relative access; closing the app does not interrupt a module transaction.
- People tune by what they see on the avatar, so the app starts from a movement and its symptoms instead of 44 implementation stages. Charts use the same formulas as the native code at a fixed example interval of 1/90 s; at runtime the module converts coefficients with the measured interval between source timestamps.
- Preset descriptions are checked against their stated results: host tests run every movement through the app's simulation of the native chain and assert the quoted brow times, jaw peak, rest leftovers, slight tongue and brow links. Balanced keeps blink snapping, rest removal and the MouthClose addition; without them the eyes do not fully open or close and the mouth stays slightly open.

### Notes & Caveats
- `versionCode` is 21. Existing mode, gate and rate files are kept. After uninstalling the module and rebooting, the settings app and the postprocessing configuration file are removed.
- The settings app is signed with the project's release key; future updates use the same key.
- Configurations load once when the payload starts, so changes take effect after Apply or the next service start.
- Verified on PICO 4 Pro / PICO OS 5.13.7 with SELinux enforcing: native numerical tests, boot integration of the app and worker, and rootless save/apply/restore covering all four presets and 44 fields. Preset values come from synthetic movements; worn response and noise have not been compared yet.

## [2.4.2] - 2026-10-24

### Fixed
- Pass the installed NDK 26.1.10909125 and CMake 3.22.1 paths explicitly as `-Ndk` and `-CmakeBin` to `build-hook.ps1`, fixing CI's selection of the runner's preinstalled NDK 27.3 / CMake 4.1.2.

### Design Rationale
- Installing a toolchain does not ensure the build selects it, so CI must explicitly select the same versions used for validation.

### Notes & Caveats
- `versionCode` is 20; runtime sources, default 90/90 targets, configuration, schema 2 / `EPI1` v2 / `X` v2 and companion requirements are unchanged.

## [2.4.1] - 2026-10-24

### Features
- Defer automatic injection until `sys.boot_completed=1` and Binder readiness from the same service instance. Early boot no longer performs injection or runtime-state cleanup.
- Bound automatic injection across consecutive unstable instances: at most three instances, replenished only after the same instance stays continuously `ready` for 60 seconds. Repeated control/watchdog initialization does not reset the count.

### Fixed
- Use `PTRACE_SEIZE` / `PTRACE_INTERRUPT` to stop and rescan all threads, verifying process/thread identity and mappings before remote execution. Read back restored GPR, FPSIMD and temporary instruction bytes before resuming; unsafe execution or restoration failures terminate the affected instance.
- Treat temporary signal stops and lack of a safe executor as injector exit `3`, not a permanent injection block. Release the control lock before the watchdog's 30-second cooldown, and return the unused automatic-injection reservation.
- Apply the existing single recovery budget to synchronous and asynchronous unsafe failures. Persist the reservation before acknowledging the failure, and avoid restarting a replacement instance that is already running.
- Serialize installation and runtime control with the same lock. Preserve saved `off` from legacy root-owned `0666` files during migration; use checked file descriptors and atomic replacement for configuration and runtime reports.
- Fix ByteSig's default-signal handling: recognize `SIG_DFL` and `SIG_IGN` before `SA_SIGINFO`, restore the default disposition and re-deliver to the same thread without changing the interrupted signal mask. Protected operations and custom handlers retain their existing behavior.
- Replace recursive uninstall cleanup with deletion of known leaf files and removal of empty directories, without traversing nested mounts. Unexpected directories may remain.

### Design Rationale
- Keep unsafe recovery separate from the unstable-instance limit: temporary preparation failures (injector exit `3`) consume neither budget, while early consecutive replacements without asynchronous failure reports remain subject to the unstable-instance limit. A new boot or explicit mode command resets the budgets.
- Keep engines initialized before hook installation running. Profile 0 and startup ET configuration are not applied retroactively; enhancement state warms up again without forcing an engine rebuild. `ready` describes installed hooks and configured targets, not reconstruction of an existing engine.
- Leave expression algorithms, inference models, default 90/90 targets and stock queue behavior unchanged. PICO system libraries remain unmodified.

### Notes & Caveats
- VersionCode is 19. Configuration paths, runtime schema 2, `EPI1` v2 / `X` v2 and companion properties are unchanged; PicoFacialBridge 0.5.0+ and UnifiedPicoModule 0.4.0+ remain the matching components. Install the scripts, injector and payload together, then reboot.
- The one-time frequency migration still applies only to installed versionCode below 18 (before 2.4.0). Reinstalling or upgrading from 2.4.0 or later preserves user-selected rates and saved `off`.
- Passed 188 offline checks (59 packaging/source, 123 shell and six existing logic-model checks), 35 injector control cases including targeted diagnostic fault checks, 20 payload file-I/O checks, four isolated uninstall checks, 19 ByteSig signal modes and 37 local callback/registry tests. The callback/registry tests do not run SNPE.
- On PICO 4 Pro / PICO OS 5.13.7 with SELinux permissive, normal boot, upgrade, off→dual and repeated ensure passed. A 45-second worn session confirmed live eye/mouth updates and action response, profile 0 initialization without retries, and normal STOP/END without a service restart. This was not a new 90 Hz throughput measurement; earlier throughput figures retain their documented scope. SELinux enforcing remains untested.

## [2.4.0] - 2026-10-18

### Features
- Eye and mouth expressions now run at 90/90 Hz by default, up from 90/24. Both paths process every eligible fresh camera input, with the two inferences for a frame running in parallel.
- Add rate files for lowering either rate: `/data/local/tmp/picoet-eye-hz` and `/data/local/tmp/picoet-mouth-hz` take a positive integer, are capped at 90, and fall back to 90 when missing or invalid. The mouth rate cannot exceed the eye rate, and frames outside the chosen rate are skipped. Setting only the mouth file to 24 gives 90/24; see the README.
- Rebuild mouth postprocessing from the raw 35-value mouth output into the 33 mouth slots. Smoothing, gated baseline adaptation and quality timing now advance by the mouth's own source time, as the eye path already did.
- `picoet.sh status` reports `effective_eye_hz` and `effective_mouth_hz`, the effective configured target rates, not measured output rates.

### Fixed
- Fix `picoet.sh dual` reporting success when the restarted eye-tracking service exited before enhancement was loaded, leaving `status` showing it unloaded and off. The command now reports the failure, and the background watchdog retries on its next pass. This also affected 2.3.0.

### Design Rationale
- Mouth smoothing involves a double k6 step whose second pass depends on the first pass's error, so the whole step is normalized to source time once rather than scaling each pass separately. When the time ratio is one, the stock floating-point order is kept: over a 2,700-frame control, all 52 float values, validity bits and source identities match the reference output exactly.
- The inference models, same-frame parallelism and stock queue-full behavior are unchanged, and rates are never lowered automatically under load. The stock 24 Hz reference period also stays as it was.

### Notes & Caveats
- The rate files are read once when the service starts. Apply a change by running `picoet.sh dual`, which restarts the service and disconnects tracking clients; the command refuses while clients are connected unless you add `--force`. Normal mode (`off`) stays fully stock.
- Fresh installs enable `dual/on` at 90/90, and an upgrade keeps a saved `off`. Installing 2.4.0 over an earlier version starts at 90/90 once; rates you set afterwards are kept when you reinstall or upgrade.
- Deploy the payload and the matching `picoet.sh` together, since the runtime state now carries both rates (schema 2).
- Mouth baseline adaptation and quality timing are time-normalized approximations, so output at different rates is close but not bit-identical.
- No PicoFacialBridge or UnifiedPicoModule changes: `EPI1` v2 and `X` v2 are unchanged, and PicoFacialBridge 0.5.0+ with UnifiedPicoModule 0.4.0+ remain the matching versions.
- Measured on an awake, tracking-ready PICO 4 Pro (not worn) by replaying 2,700 recorded camera inputs at 90/90 through a test harness that drives the module's expression-processing algorithm: eye and mouth computation completed at 89.80 Hz, with six inputs dropped by the stock full-queue rule and no inference failures. With VRCFT-Enhance and desktop VRChat, 2,633 sources (87.80 Hz) carried eye and mouth together through `X`, SDK IPC and OSC with values matching at each stage; the loopback packet capture dropped packets, so the downstream counts are verifiable lower bounds. The replay was not run through the installed Magisk package and does not cover live camera copying or Virtual Desktop decoding and rendering. See the README for details.

## [2.3.0] - 2026-10-17

### Features
- Run the complete independent eye-expression path on fresh camera inputs while keeping the stock mouth chain at about 24 Hz, with same-frame eye/mouth inference in parallel.
- Export `EPI1` v2 with separate left-eye, right-eye and mouth source identities and update bits for `X` v2 companion builds.

### Changed
- Keep the toolchain's default GNU Build ID on the hook payload and helpers, and drop the build-time check that rejected it. The Build ID is a normal part of the link output and not related to the module's own integrity checks, which are unchanged.

### Design Rationale
- Normalize eye smoothing to each eye's source-time interval. Quality and reference decisions use each eye's effective observation time, so missing frames pause the window and repeated or backward sources do not advance it.
- Apply SNPE profile 0 only to the first eligible builder during guarded, uninitialized FaceTrackor eye/mouth initialization. Native eye tracking, runtime selection, priority and retry settings remain stock.

### Notes & Caveats
- Requires PicoFacialBridge 0.5.0 or later and UnifiedPicoModule 0.4.0 or later for the `X` v2 path; the earlier 0.4.0 / 0.3.0 pair supports the `X` v1 path only.
- Keep P1, boot loading, mode switching, dark-image admission, reference protection, within-eye rules, filtering and quantization. A partially failed owner remains sealed until normal lifecycle reconstruction.
- Validated on a PICO 4 Pro with PicoFacialBridge 0.5.0, UnifiedPicoModule 0.4.0 and official VRCFT 5.4.5 in an 84-second worn Virtual Desktop session with Cymple mouth tracking and PICO eyes: about 89.7 `X` packets per second reached the PC, each with a new eye source. PICO eyes with face tracking also ran normally. This was a short session, not a long-duration stability test.
- The official VRCFT host passes this stream to OSC at roughly 61–78 Hz on the test PC. The optional [VRCFT-Enhance](https://github.com/WolalaQAQ/VRCFT-Enhance) raises it to about 87–88 Hz; see the README.

## [2.2.0] - 2026-10-15

### Features
- Decouple the facial expression model: EyeLook, Blink, Wide and the brow channels are computed and filtered per eye, each with its own quality window, reference image, numerical history and Kalman filter.
- Open the service-local gate (`PXR::EyeUtil::isBusinessDev` -> true) so the eye-tracking service writes real pupil diameter data to shared memory.
- Export the filtered right inner brow and the per-eye quality states to the facial prefix as the `EPI1` extension, which PicoFacialBridge forwards as `X` packets.

### Changed
- Remove the native gaze modifications: the per-eye single-eye inference dispatch, the plugin-tail leaf and the left/right eye-mode patch. Combined gaze now remains fully stock.
- Accept `on` as a synonym for `dual` in `picoet.sh`.

### Fixed
- Fix SELinux policy loading on enforcing builds (#3): use Magisk statement syntax, allow traversal of `/data/adb` and the module tree, replace the nonexistent `mem` class with `/proc` metadata permissions, and name the service type explicitly for `execmem` instead of using `self`.
- Include the project license and third-party notices in the Magisk ZIP, with the xDL, linux-syscall-support and BSD header notices used by ShadowHook.

### Design Rationale
- The stock model mixes the two eyes before output, so one eye's closure, quality or history can change the other side. The independent path keeps each eye's own raw inference result, quality window, reference and history while the stock mouth processing and owner lifecycle keep running.
- Reuse the stock per-eye rules instead of approximating them: blink endpoints, the within-eye inner/outer brow linkage and the `correct`->`predict` Kalman order, instantiated once per eye inside the service.

### Notes & Caveats
- Validated on PICO 4 Pro / PICO OS 5.13.7 with SELinux permissive: recorded inputs reproduce the independent output and match the stock baseline on all non-eye coefficients and the mouth validity. Recorded eye images replayed on the headset through native eye inference reached official VRCFT 5.4.5 via PicoFacialBridge 0.4.0 and UnifiedPicoModule 0.3.0 with `E` and `X` values matching their source outputs. The recording is about 23.7 Hz and was replayed in an accelerated loop, so this verifies inference throughput and transport, not an original 90 Hz camera sequence.
- Requires PicoFacialBridge 0.4.0 or later and UnifiedPicoModule 0.3.0 or later for the per-eye `X` path. Single-eye quality failure (classification 0), staggered reference rebuild, a live mouth-output comparison and long live-camera use are not yet covered.
- PICO 4 Enterprise with SELinux enforcing remains unverified; the policy update requires a module reinstall and reboot.
- The extension carries both inner-brow sides, but the host-side brow parameters used by current avatars average them. The original within-eye inner-to-outer brow write-back is intentionally kept.
- The build now fails if a payload or helper contains a GNU Build ID.

## [2.1.0] - 2026-10-11

### Fixed
- Make dual output independent per eye and remove the shared fused-filter residual. Failure clears only that eye's gaze-valid bit while the other keeps updating.
- Store per-frame results in thread-local state and preserve caller registers and floating-point state in Hook B. Combined gaze retains the original processing.
- Fix enhancement failing to re-enable when Magisk launches scripts with relative paths.

### Changed
- Use two control modes: enhanced (`dual/on`) and normal (`off/off`). Remove the `left`, `right` and separate `gate` commands.
- Make the Magisk Action button switch according to actual readiness and retry enabling after failed loading.
- At upgrade and boot, normalize a saved `off` to `off/off` and other previous settings to `dual/on`.
- Strip ELF debug information before packaging.

## [2.0.4] - 2026-10-08

### Changed
- Default fresh installs to `dual` + `gate on`, automatically enabling genuine per-eye gaze and pupil data after reboot without manual mode selection. Installation messages show the saved state.
- Preserve valid mode/gate settings on upgrade, including `off` and `gate off`. Runtime failures still advertise only successfully installed hooks, never a forced enhanced state.

### Validation
- Android NDK builds, hook shape checks, shell/PowerShell syntax checks, module packaging and public-content checks pass.
- The new installation defaults have not yet been validated on a headset.

## [2.0.3] - 2026-10-03

### Fixed
- Save and restore the executor's complete general-purpose and FPSIMD context during injection. Refuse remote calls if the context cannot be saved.
- Verify the remote-call return trap. Timeouts, unexpected signals and failed restoration terminate the affected service instead of resuming a half-finished loader call. Automatic recovery allows one fresh-process retry per boot or explicit mode/gate command; subsequent failures stop automatic injection.
- Disable ShadowHook's ELF-gap allocation fallback in this integration so it cannot overwrite the hand-written Hook B leaf in the plugin tail.
- Publish the hooks actually installed, using atomic runtime reports bound to the service PID and start time. Pending or failed plugin installation no longer advertises independent dual gaze.
- Reconcile watchdog state every second, including asynchronous plugin completion, service replacement and read-only mapping fragments. Serialize watchdog and manual control commands.
- Stop all plugin installation after service compatibility or hook initialization fails, and require plugin guards before applying left/right patches. Explicit `gate off` remains supported.

### Changed
- Extend `status` with installation phase, applied mode/gate and automatic-recovery stop reasons.
- Preserve the running instance's advertised state when staging an upgrade; clear runtime reports at boot and uninstall.

### Validation
- Android NDK builds, hook shape checks, shell/PowerShell syntax checks and module packaging pass.
- This release's register restoration, failure recovery and runtime-state permissions have not yet been revalidated on a headset. The supported firmware remains PICO OS 5.13.7 on PICO 4 Pro.

## [2.0.2] - 2026-10-02

### Added
- Initial public runtime-injection release with a service-local per-eye gate and off, left, right and dual gaze modes.
- Magisk lifecycle scripts, transient companion-app mode properties, firmware guards and source-only hook builds without bundled PICO libraries.
