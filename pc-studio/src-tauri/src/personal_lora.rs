//! Pure-Rust local personal LoRA fine-tuning runner and model/recording catalog for PC Studio.

use crate::face_model::enumerate_gpu_adapters;
use chrono::{DateTime, Utc};
use picoet_personal_lora::onnx_io::{
    load_compatible_base_snapshot, validate_compatible_base_onnx, BaseModelInfo, BaseModelSnapshot,
};
use picoet_personal_lora::supervision::{
    inspect_capture_jsonl, inspect_capture_jsonl_cancellable, load_capture_jsonl_cancellable,
    validate_studio_session_manifest, CaptureInspection, FinetuneMode,
};
use picoet_personal_lora::train::{
    finetune_and_export_from_snapshot, is_cancelled_error, FinetuneConfig, FinetuneHooks,
    FinetuneProgress, TrainSummary, CANCELLED_ERR_MSG,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::UNIX_EPOCH;

type FileStamp = (u64, u128);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((meta.len(), mtime_ns))
}

fn file_mtime_rfc3339(path: &Path) -> String {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .map(|st| DateTime::<Utc>::from(st).to_rfc3339())
        .unwrap_or_default()
}

fn parse_rfc3339_utc_nanos(s: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .and_then(|dt| dt.with_timezone(&Utc).timestamp_nanos_opt())
}

fn strip_win_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    #[cfg(windows)]
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        return stripped.to_string();
    }
    s.into_owned()
}

fn paths_same_file(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    match (fs::canonicalize(a).ok(), fs::canonicalize(b).ok()) {
        (Some(ca), Some(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Fast sidecar-only inspection of `(onnx_path)` without reading the 23 MB ONNX file.
fn read_sidecar_personal_info(onnx_path: &Path) -> (bool, Option<String>) {
    let json_path = onnx_path.with_extension("json");
    let Ok(raw) = fs::read_to_string(&json_path) else {
        return (false, None);
    };
    let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
        return (false, None);
    };
    let Some(pl) = meta.get("personal_lora").and_then(|v| v.as_object()) else {
        return (false, None);
    };
    let base_path = pl
        .get("base_model_path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    (true, base_path)
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingSessionSummary {
    pub session_id: String,
    pub path: String,
    pub dir: String,
    pub preset_id: String,
    pub created_at: String,
    pub usable_frames: usize,
    pub unique_steps: usize,
    pub has_neutral: bool,
    pub suggested_mode: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonalModelEntry {
    pub path: String,
    pub name: String,
    pub mode: String,
    pub created_at: String,
    pub base_model_path: String,
    pub kept_epoch0: bool,
    pub best_epoch: usize,
    pub n_frames: usize,
    pub backend: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BaseModelStatus {
    pub path: String,
    pub compatible: bool,
    pub from_personal_parent: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartPersonalLoraRequest {
    pub session_path: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default = "default_backend")]
    pub backend: String,
    #[serde(default)]
    pub base_model_path: Option<String>,
}

fn default_mode() -> String {
    "curated24".to_string()
}

fn default_backend() -> String {
    "auto".to_string()
}

struct PrepareSlotGuard {
    inner: Arc<Mutex<RunnerInner>>,
    job_id: u64,
    armed: bool,
}

impl PrepareSlotGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PrepareSlotGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.preparing_job_id == Some(self.job_id) {
                st.preparing_job_id = None;
                if !st.running {
                    st.cancel_flag = None;
                    if st.state == "cancelling" {
                        st.state = "cancelled".to_string();
                    }
                }
            }
        }
    }
}

pub struct PreparedPersonalLoraJob {
    guard: PrepareSlotGuard,
    job_id: u64,
    cancel_flag: Arc<AtomicBool>,
    session_path: PathBuf,
    base_onnx: PathBuf,
    base_json: PathBuf,
    base_record: String,
    snapshot: BaseModelSnapshot,
    expected_config_model_path: String,
    explicit_base: bool,
    mode: FinetuneMode,
    backend_req: String,
    usable_frames: usize,
}

struct CachedCatalog {
    for_model_path: String,
    sessions: Vec<RecordingSessionSummary>,
    models: Vec<PersonalModelEntry>,
    base_model: BaseModelStatus,
    active_is_personal: bool,
    active_base_model_path: Option<String>,
}

struct RunnerInner {
    job_id: u64,
    preparing_job_id: Option<u64>,
    closing: bool,
    running: bool,
    state: String,
    mode: Option<String>,
    backend_req: Option<String>,
    session_path: Option<String>,
    progress: Option<FinetuneProgress>,
    summary: Option<TrainSummary>,
    error: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
    catalog_gen: u64,
    catalog_cache: Option<Arc<CachedCatalog>>,
    has_hardware_gpu: bool,
}

impl RunnerInner {
    fn new(has_hardware_gpu: bool) -> Self {
        Self {
            job_id: 0,
            preparing_job_id: None,
            closing: false,
            running: false,
            state: "idle".to_string(),
            mode: None,
            backend_req: None,
            session_path: None,
            progress: None,
            summary: None,
            error: None,
            cancel_flag: None,
            catalog_gen: 0,
            catalog_cache: None,
            has_hardware_gpu,
        }
    }
}

pub struct PersonalLoraRunner {
    data_dir: PathBuf,
    inner: Arc<Mutex<RunnerInner>>,
    /// Dedicated lock for joining the worker thread so `close()` always synchronizes even if
    /// `cancel()` was called earlier.
    worker: Mutex<Option<JoinHandle<()>>>,
    session_cache: Mutex<HashMap<PathBuf, (FileStamp, CaptureInspection)>>,
    onnx_compat_cache:
        Mutex<HashMap<PathBuf, (FileStamp, FileStamp, Result<BaseModelInfo, String>)>>,
}

impl PersonalLoraRunner {
    pub fn new(data_dir: PathBuf) -> Self {
        let has_hw_gpu = enumerate_gpu_adapters().iter().any(|a| !a.is_software);
        Self::with_gpu_hint(data_dir, has_hw_gpu)
    }

    pub fn with_gpu_hint(data_dir: PathBuf, has_hardware_gpu: bool) -> Self {
        Self {
            data_dir,
            inner: Arc::new(Mutex::new(RunnerInner::new(has_hardware_gpu))),
            worker: Mutex::new(None),
            session_cache: Mutex::new(HashMap::new()),
            onnx_compat_cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_running(&self) -> bool {
        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.running || st.preparing_job_id.is_some()
    }

    pub fn invalidate_cache(&self) {
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        st.catalog_gen = st.catalog_gen.wrapping_add(1);
        st.catalog_cache = None;
    }

    fn personal_models_dir(&self) -> PathBuf {
        self.data_dir.join("models").join("personal")
    }

    fn recordings_dir(&self) -> PathBuf {
        self.data_dir.join("recordings")
    }

    fn default_lite_model_path(&self) -> PathBuf {
        self.data_dir
            .join("models")
            .join("mouth50-lite-v2")
            .join("pico_mouth50_lite_v2.onnx")
    }

    fn cached_validate_onnx(&self, onnx_path: &Path) -> Result<BaseModelInfo, String> {
        let json_path = onnx_path.with_extension("json");
        let Some(onnx_stamp) = file_stamp(onnx_path) else {
            return Err(format!("Base ONNX model not found: {}", onnx_path.display()));
        };
        let Some(json_stamp) = file_stamp(&json_path) else {
            return Err(format!(
                "Adjacent model manifest JSON not found: {}",
                json_path.display()
            ));
        };
        let key = onnx_path.to_path_buf();
        if let Some((os, js, res)) = self
            .onnx_compat_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            if *os == onnx_stamp && *js == json_stamp {
                return res.clone();
            }
        }
        let res = validate_compatible_base_onnx(onnx_path, &json_path).map_err(|e| e.to_string());
        self.onnx_compat_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (onnx_stamp, json_stamp, res.clone()));
        res
    }

    fn cached_inspect_session(&self, samples_jsonl: &Path) -> Option<CaptureInspection> {
        let stamp = file_stamp(samples_jsonl)?;
        let key = samples_jsonl.to_path_buf();
        if let Some((prev_stamp, info)) = self
            .session_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            if *prev_stamp == stamp {
                return Some(info.clone());
            }
        }
        let info = inspect_capture_jsonl(samples_jsonl).ok()?;
        self.session_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, (stamp, info.clone()));
        Some(info)
    }

    fn is_valid_non_personal_base(&self, path: &Path) -> bool {
        match self.cached_validate_onnx(path) {
            Ok(info) => !info.is_personal_lora,
            Err(_) => false,
        }
    }

    fn resolve_verified_restore_base(&self, recorded_base: Option<&str>) -> Option<String> {
        if let Some(orig) = recorded_base {
            let p = Path::new(orig);
            if self.is_valid_non_personal_base(p) {
                return Some(orig.to_string());
            }
        }
        let def = self.default_lite_model_path();
        if self.is_valid_non_personal_base(&def) {
            return Some(def.to_string_lossy().into_owned());
        }
        None
    }

    fn resolve_base_model(
        &self,
        current_model_path: &str,
        explicit: Option<&str>,
    ) -> (BaseModelStatus, bool, Option<String>) {
        let current_trimmed = current_model_path.trim();
        let (active_is_personal, recorded_base) = if !current_trimmed.is_empty() {
            read_sidecar_personal_info(Path::new(current_trimmed))
        } else {
            (false, None)
        };
        let verified_restore_base = if active_is_personal {
            self.resolve_verified_restore_base(recorded_base.as_deref())
        } else {
            None
        };

        // 1. Explicit override if provided
        if let Some(exp) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return match self.cached_validate_onnx(Path::new(exp)) {
                Ok(_) => (
                    BaseModelStatus {
                        path: exp.to_string(),
                        compatible: true,
                        from_personal_parent: false,
                        error: None,
                    },
                    active_is_personal,
                    verified_restore_base,
                ),
                Err(e) => (
                    BaseModelStatus {
                        path: exp.to_string(),
                        compatible: false,
                        from_personal_parent: false,
                        error: Some(e),
                    },
                    active_is_personal,
                    verified_restore_base,
                ),
            };
        }

        // 2. If active model is already a personal fine-tuned model, NEVER stack on top of it:
        // either resolve its verified non-personal base model, or require downloading/selecting the base model.
        if active_is_personal {
            if let Some(ref orig_base) = verified_restore_base {
                return (
                    BaseModelStatus {
                        path: orig_base.clone(),
                        compatible: true,
                        from_personal_parent: true,
                        error: None,
                    },
                    active_is_personal,
                    verified_restore_base,
                );
            }
            return (
                BaseModelStatus {
                    path: String::new(),
                    compatible: false,
                    from_personal_parent: true,
                    error: Some(
                        "The original Lite v2 base model for this personal model was not found. Re-download or select the Lite v2 base model on the Tracking page before fine-tuning again."
                            .to_string(),
                    ),
                },
                active_is_personal,
                None,
            );
        }

        // 3. Active model directly if compatible
        if !current_trimmed.is_empty() {
            match self.cached_validate_onnx(Path::new(current_trimmed)) {
                Ok(_) => {
                    return (
                        BaseModelStatus {
                            path: current_trimmed.to_string(),
                            compatible: true,
                            from_personal_parent: false,
                            error: None,
                        },
                        active_is_personal,
                        verified_restore_base,
                    );
                }
                Err(active_err) => {
                    let def_onnx = self.default_lite_model_path();
                    if self.cached_validate_onnx(&def_onnx).is_ok() {
                        return (
                            BaseModelStatus {
                                path: def_onnx.to_string_lossy().into_owned(),
                                compatible: true,
                                from_personal_parent: false,
                                error: None,
                            },
                            active_is_personal,
                            verified_restore_base,
                        );
                    }
                    return (
                        BaseModelStatus {
                            path: current_trimmed.to_string(),
                            compatible: false,
                            from_personal_parent: false,
                            error: Some(active_err),
                        },
                        active_is_personal,
                        verified_restore_base,
                    );
                }
            }
        }

        // 4. Default Lite v2 installed in data_dir
        let def_onnx = self.default_lite_model_path();
        if self.cached_validate_onnx(&def_onnx).is_ok() {
            return (
                BaseModelStatus {
                    path: def_onnx.to_string_lossy().into_owned(),
                    compatible: true,
                    from_personal_parent: false,
                    error: None,
                },
                active_is_personal,
                verified_restore_base,
            );
        }

        (
            BaseModelStatus {
                path: String::new(),
                compatible: false,
                from_personal_parent: false,
                error: Some(
                    "Download or select the Lite v2 default whole-mouth model on the Tracking page first."
                        .to_string(),
                ),
            },
            active_is_personal,
            verified_restore_base,
        )
    }

    fn scan_recordings(&self) -> Vec<RecordingSessionSummary> {
        let root = self.recordings_dir();
        let Ok(entries) = fs::read_dir(&root) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let samples_jsonl = dir.join("samples.jsonl");
            if !samples_jsonl.is_file() {
                continue;
            }
            // Enforce identical sealed/role-C/complete-manifest policy across scan, prepare, and load.
            let Ok(manifest_info) = validate_studio_session_manifest(&dir) else {
                continue;
            };
            let manifest_path = dir.join("manifest.json");
            let manifest: Option<Value> = fs::read_to_string(&manifest_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
            let Some(info) = self.cached_inspect_session(&samples_jsonl) else {
                continue;
            };
            if info.total_usable_frames < 4 {
                continue;
            }
            let session_id = manifest
                .as_ref()
                .and_then(|m| m.get("session_id"))
                .and_then(|v| v.as_str())
                .map(String::from)
                .unwrap_or_else(|| {
                    dir.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string()
                });
            let preset_id = manifest
                .as_ref()
                .and_then(|m| m.get("capture_plan"))
                .and_then(|p| p.get("id").or_else(|| p.get("preset_id")))
                .and_then(|v| v.as_str())
                .map(String::from)
                .or_else(|| manifest_info.preset_id.clone())
                .unwrap_or_default();
            let created_at = manifest_info
                .created_at
                .clone()
                .unwrap_or_else(|| file_mtime_rfc3339(&samples_jsonl));
            out.push(RecordingSessionSummary {
                session_id,
                path: strip_win_verbatim_prefix(&samples_jsonl),
                dir: strip_win_verbatim_prefix(&dir),
                preset_id,
                created_at,
                usable_frames: info.total_usable_frames,
                unique_steps: info.unique_steps,
                has_neutral: info.has_neutral,
                suggested_mode: info.suggested_mode,
            });
        }
        out.sort_by(|a, b| {
            parse_rfc3339_utc_nanos(&b.created_at)
                .cmp(&parse_rfc3339_utc_nanos(&a.created_at))
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| b.session_id.cmp(&a.session_id))
        });
        out
    }

    fn scan_personal_models(&self, current_model_path: &str) -> Vec<PersonalModelEntry> {
        let dir = self.personal_models_dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };
        let active_canon = if current_model_path.trim().is_empty() {
            None
        } else {
            fs::canonicalize(current_model_path).ok()
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
            {
                continue;
            }
            let json_path = path.with_extension("json");
            let Ok(raw) = fs::read_to_string(&json_path) else {
                continue;
            };
            let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(pl) = meta.get("personal_lora").filter(|v| v.is_object()) else {
                continue;
            };
            let pl = Some(pl);
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let path_str = strip_win_verbatim_prefix(&path);
            let is_active = match (&active_canon, fs::canonicalize(&path).ok()) {
                (Some(a), Some(b)) => a == &b,
                _ => path_str == current_model_path.trim(),
            };
            out.push(PersonalModelEntry {
                path: path_str,
                name,
                mode: pl
                    .and_then(|p| p.get("mode"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("curated24")
                    .to_string(),
                created_at: pl
                    .and_then(|p| p.get("created_at_utc"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| file_mtime_rfc3339(&path)),
                base_model_path: pl
                    .and_then(|p| p.get("base_model_path"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                kept_epoch0: pl
                    .and_then(|p| p.get("kept_epoch0"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                best_epoch: pl
                    .and_then(|p| p.get("best_epoch"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize,
                n_frames: pl
                    .and_then(|p| p.get("n_frames"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0) as usize,
                backend: pl
                    .and_then(|p| p.get("backend"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                active: is_active,
            });
        }
        out.sort_by(|a, b| {
            parse_rfc3339_utc_nanos(&b.created_at)
                .cmp(&parse_rfc3339_utc_nanos(&a.created_at))
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| b.name.cmp(&a.name))
        });
        out
    }

    /// Build status JSON without any TOCTOU `.unwrap()` race and without timer-driven polling I/O.
    fn build_status(&self, current_model_path: &str, force_scan: bool) -> Value {
        let (cached, scan_gen): (Option<Arc<CachedCatalog>>, u64) = {
            let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let c = if force_scan {
                None
            } else {
                st.catalog_cache
                    .as_ref()
                    .filter(|c| c.for_model_path == current_model_path)
                    .cloned()
            };
            (c, st.catalog_gen)
        };

        let catalog = match cached {
            Some(c) => c,
            None => {
                let sessions = self.scan_recordings();
                let models = self.scan_personal_models(current_model_path);
                let (base_model, active_is_personal, active_base_model_path) =
                    self.resolve_base_model(current_model_path, None);
                let fresh = Arc::new(CachedCatalog {
                    for_model_path: current_model_path.to_string(),
                    sessions,
                    models,
                    base_model,
                    active_is_personal,
                    active_base_model_path,
                });
                let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if st.catalog_gen == scan_gen {
                    st.catalog_cache = Some(Arc::clone(&fresh));
                }
                fresh
            }
        };

        let st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let is_preparing = !st.running && st.preparing_job_id.is_some();
        let state_str = if is_preparing { "preparing" } else { st.state.as_str() };
        json!({
            "available": true,
            "running": st.running || is_preparing,
            "preparing": is_preparing,
            "state": state_str,
            "mode": st.mode,
            "backend_req": st.backend_req,
            "session_path": st.session_path,
            "progress": st.progress,
            "summary": st.summary,
            "error": st.error,
            "has_hardware_gpu": st.has_hardware_gpu,
            "base_model": catalog.base_model,
            "active_is_personal": catalog.active_is_personal,
            "active_base_model_path": catalog.active_base_model_path,
            "sessions": catalog.sessions,
            "models": catalog.models,
        })
    }

    pub fn status(&self, current_model_path: &str) -> Value {
        self.build_status(current_model_path, false)
    }

    pub fn refresh(&self, current_model_path: &str) -> Value {
        self.build_status(current_model_path, true)
    }

    /// Perform all potentially slow file-system and ONNX validation outside `runtime_control`.
    /// Registers a `Preparing` slot with a cancel flag first so `cancel()` and `close()` never miss in-flight setup.
    pub fn prepare_start(
        &self,
        req: StartPersonalLoraRequest,
        current_model_path: &str,
    ) -> Result<PreparedPersonalLoraJob, String> {
        let mode = FinetuneMode::parse(req.mode.trim()).map_err(|e| e.to_string())?;
        let backend_req = match req.backend.trim() {
            "auto" | "wgpu" | "cpu" => req.backend.trim().to_string(),
            other => {
                return Err(format!(
                    "Unsupported compute backend '{other}' (expected auto, wgpu, or cpu)"
                ))
            }
        };

        let (job_id, cancel_flag) = {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if st.closing {
                return Err("Application is shutting down.".to_string());
            }
            if st.running || st.preparing_job_id.is_some() {
                return Err("Personal model fine-tuning is already running.".to_string());
            }
            st.job_id = st.job_id.wrapping_add(1);
            let jid = st.job_id;
            let flag = Arc::new(AtomicBool::new(false));
            st.preparing_job_id = Some(jid);
            st.cancel_flag = Some(Arc::clone(&flag));
            (jid, flag)
        };
        let guard = PrepareSlotGuard {
            inner: Arc::clone(&self.inner),
            job_id,
            armed: true,
        };

        if cancel_flag.load(Ordering::Acquire) {
            return Err(CANCELLED_ERR_MSG.to_string());
        }

        let raw_session = PathBuf::from(req.session_path.trim());
        if !raw_session.is_file() {
            return Err("Select a recorded expression session before starting fine-tuning.".to_string());
        }
        // Constrain session_path strictly inside this studio's recordings directory
        let rec_root = self.recordings_dir();
        let rec_canon = fs::canonicalize(&rec_root)
            .map_err(|_| "Recordings directory does not exist.".to_string())?;
        let session_canon = fs::canonicalize(&raw_session)
            .map_err(|e| format!("Failed to resolve recording path: {e}"))?;
        // Strictly require <recordings>/<session_dir>/samples.jsonl (depth 1) — never recordings/samples.jsonl!
        let session_dir = session_canon.parent();
        let is_depth1_session = session_dir
            .and_then(|d| d.parent())
            .is_some_and(|p| p == rec_canon.as_path());
        if !is_depth1_session
            || session_canon.file_name().and_then(|n| n.to_str()) != Some("samples.jsonl")
        {
            return Err(
                "Only individual recordings inside this studio's recordings folder can be used for personal fine-tuning."
                    .to_string(),
            );
        }

        // Enforce identical strict Studio manifest policy (requires complete non-sealed manifest.json)
        let session_dir = session_dir.unwrap();
        validate_studio_session_manifest(session_dir).map_err(|e| e.to_string())?;

        let inspection = inspect_capture_jsonl_cancellable(
            &session_canon,
            Some(cancel_flag.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        if !inspection.has_neutral {
            return Err(
                "This recording has no relaxed (neutral) frames. Record a guided session that includes the Relax step first."
                    .to_string(),
            );
        }
        if inspection.total_usable_frames < 8 || inspection.unique_steps < 2 {
            return Err(
                "This recording does not have enough usable expression poses for fine-tuning."
                    .to_string(),
            );
        }

        let explicit_base = req
            .base_model_path
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let (base_status, _, _) =
            self.resolve_base_model(current_model_path, req.base_model_path.as_deref());
        if !base_status.compatible {
            return Err(base_status.error.unwrap_or_else(|| {
                "Incompatible model for personal fine-tuning (Lite v2 required).".to_string()
            }));
        }
        let base_onnx = PathBuf::from(&base_status.path);
        let base_json = base_onnx.with_extension("json");
        if cancel_flag.load(Ordering::Acquire) {
            return Err(CANCELLED_ERR_MSG.to_string());
        }
        // Load single immutable base snapshot ONCE so validation, training, and export share identical bytes.
        let snapshot = load_compatible_base_snapshot(&base_onnx, &base_json)
            .map_err(|e| e.to_string())?;
        if snapshot.info().is_personal_lora && !explicit_base {
            return Err(
                "Cannot stack personal fine-tuning onto another personal model; select or download the Lite v2 base model first."
                    .to_string(),
            );
        }
        if cancel_flag.load(Ordering::Acquire) {
            return Err(CANCELLED_ERR_MSG.to_string());
        }

        Ok(PreparedPersonalLoraJob {
            guard,
            job_id,
            cancel_flag,
            session_path: session_canon,
            base_onnx,
            base_json,
            base_record: base_status.path,
            snapshot,
            expected_config_model_path: current_model_path.trim().to_string(),
            explicit_base,
            mode,
            backend_req,
            usable_frames: inspection.total_usable_frames,
        })
    }

    /// Fast state transition and worker spawn (safe to call while holding `runtime_control`;
    /// performs zero directory scans while locked).
    pub fn spawn_prepared(
        &self,
        mut job: PreparedPersonalLoraJob,
        current_model_path: &str,
    ) -> Result<(), String> {
        let same_model_pair = job.expected_config_model_path == current_model_path.trim()
            || (paths_same_file(&job.expected_config_model_path, current_model_path)
                && paths_same_file(
                    &Path::new(&job.expected_config_model_path).with_extension("json").to_string_lossy(),
                    &Path::new(current_model_path.trim()).with_extension("json").to_string_lossy(),
                ));
        if !job.explicit_base && !same_model_pair {
            return Err(
                "Active model changed while preparing personal fine-tuning; please try starting again."
                    .to_string(),
            );
        }

        let now_utc = Utc::now();
        let stamp = now_utc.format("%Y%m%d_%H%M%S").to_string();
        let created_at_utc = now_utc.to_rfc3339();
        let out_dir = self.personal_models_dir();
        let out_onnx = out_dir.join(format!(
            "pico_mouth50_personal_{}_{stamp}_j{}.onnx",
            job.mode.as_str(),
            job.job_id
        ));

        let max_per_step = match job.mode {
            FinetuneMode::Tongue6 => 15,
            FinetuneMode::Curated24 => 12,
            FinetuneMode::All50 => 10,
        };
        let cfg = FinetuneConfig {
            mode: job.mode.as_str().to_string(),
            ..Default::default()
        };

        // Reap any previously finished worker handle before acquiring state lock
        if let Some(prev) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = prev.join();
        }

        let inner_arc = Arc::clone(&self.inner);
        let mut worker_slot = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if st.closing {
            return Err("Application is shutting down.".to_string());
        }
        if st.running || st.preparing_job_id != Some(job.job_id) {
            return Err("Personal model fine-tuning is already running.".to_string());
        }
        if job.cancel_flag.load(Ordering::Acquire) {
            st.preparing_job_id = None;
            st.cancel_flag = None;
            st.state = "cancelled".to_string();
            job.guard.disarm();
            return Err(CANCELLED_ERR_MSG.to_string());
        }

        let job_id = job.job_id;
        let has_hw_gpu = st.has_hardware_gpu;
        st.preparing_job_id = None;
        st.running = true;
        st.state = "running".to_string();
        st.mode = Some(job.mode.as_str().to_string());
        st.backend_req = Some(job.backend_req.clone());
        st.session_path = Some(strip_win_verbatim_prefix(&job.session_path));
        st.progress = Some(FinetuneProgress {
            phase: "loading".to_string(),
            epoch: 0,
            total_epochs: cfg.epochs,
            backend: job.backend_req.clone(),
            n_frames: job.usable_frames,
            ep0_score: None,
            best_score: None,
            best_epoch: 0,
            elapsed_s: 0.0,
        });
        st.summary = None;
        st.error = None;
        st.cancel_flag = Some(Arc::clone(&job.cancel_flag));
        st.catalog_gen = st.catalog_gen.wrapping_add(1);
        st.catalog_cache = None;
        job.guard.disarm();

        let cancel_for_worker = Arc::clone(&job.cancel_flag);
        let inner_for_progress = Arc::clone(&inner_arc);
        let note = format!(
            "Personal fine-tuned model ({}, {} frames max/step)",
            job.mode.as_str(),
            max_per_step
        );
        let PreparedPersonalLoraJob {
            session_path,
            base_onnx,
            base_json,
            base_record,
            snapshot,
            backend_req,
            ..
        } = job;

        let handle = thread::Builder::new()
            .name("personal-lora-finetune".to_string())
            .spawn(move || {
                let progress_cb = Arc::new(move |prog: FinetuneProgress| {
                    let mut g = inner_for_progress.lock().unwrap_or_else(|e| e.into_inner());
                    if g.job_id == job_id {
                        g.progress = Some(prog);
                    }
                });
                let hooks = FinetuneHooks {
                    cancel: Some(Arc::clone(&cancel_for_worker)),
                    on_progress: Some(progress_cb),
                    allow_wgpu: Some(has_hw_gpu),
                    base_model_path_record: Some(base_record),
                    created_at_utc: Some(created_at_utc),
                };

                enum WorkerOutcome {
                    Completed(TrainSummary),
                    Cancelled,
                    Failed(String),
                }
                let caught = catch_unwind(AssertUnwindSafe(|| -> WorkerOutcome {
                    if cancel_for_worker.load(Ordering::Acquire) {
                        return WorkerOutcome::Cancelled;
                    }
                    let dataset = match load_capture_jsonl_cancellable(
                        &session_path,
                        max_per_step,
                        Some(cancel_for_worker.as_ref()),
                    ) {
                        Ok(d) => d,
                        Err(e) => {
                            return if is_cancelled_error(&e) {
                                WorkerOutcome::Cancelled
                            } else {
                                WorkerOutcome::Failed(e.to_string())
                            };
                        }
                    };
                    match finetune_and_export_from_snapshot(
                        &snapshot,
                        &base_onnx,
                        &base_json,
                        &dataset,
                        &out_onnx,
                        &cfg,
                        &backend_req,
                        &note,
                        &hooks,
                    ) {
                        Ok(summary) => WorkerOutcome::Completed(summary),
                        Err(e) => {
                            if is_cancelled_error(&e) {
                                WorkerOutcome::Cancelled
                            } else {
                                WorkerOutcome::Failed(e.to_string())
                            }
                        }
                    }
                }));

                let outcome = match caught {
                    Ok(o) => o,
                    Err(panic_payload) => {
                        let msg = panic_payload
                            .downcast_ref::<&str>()
                            .map(|s| (*s).to_string())
                            .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "Unexpected compute backend panic".to_string());
                        WorkerOutcome::Failed(format!("Personal fine-tuning compute error: {msg}"))
                    }
                };

                let mut g = inner_arc.lock().unwrap_or_else(|e| e.into_inner());
                if g.job_id != job_id {
                    return;
                }
                g.running = false;
                g.cancel_flag = None;
                g.catalog_gen = g.catalog_gen.wrapping_add(1);
                g.catalog_cache = None;
                match outcome {
                    WorkerOutcome::Completed(summary) => {
                        g.state = "completed".to_string();
                        g.summary = Some(summary);
                        g.error = None;
                    }
                    WorkerOutcome::Cancelled => {
                        g.state = "cancelled".to_string();
                        g.error = None;
                    }
                    WorkerOutcome::Failed(msg) => {
                        g.state = "failed".to_string();
                        g.error = Some(msg);
                    }
                }
            })
            .map_err(|e| {
                st.running = false;
                st.state = "failed".to_string();
                st.error = Some(format!("Failed to start fine-tuning worker thread: {e}"));
                st.cancel_flag = None;
                format!("Failed to start fine-tuning worker thread: {e}")
            })?;

        *worker_slot = Some(handle);
        Ok(())
    }

    pub fn start(
        &self,
        req: StartPersonalLoraRequest,
        current_model_path: &str,
    ) -> Result<Value, String> {
        let prepared = self.prepare_start(req, current_model_path)?;
        self.spawn_prepared(prepared, current_model_path)?;
        Ok(self.build_status(current_model_path, false))
    }

    /// Non-blocking cancel: signals the worker (or preparing job) immediately and transitions state to `"cancelling"`.
    pub fn cancel(&self, current_model_path: &str) -> Value {
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref flag) = st.cancel_flag {
                flag.store(true, Ordering::Release);
            }
            if st.running || st.preparing_job_id.is_some() {
                st.state = "cancelling".to_string();
            }
        }
        self.build_status(current_model_path, false)
    }

    /// Fast, validated deletion of a generated personal model pair (safe to call under `runtime_control`;
    /// caller refreshes status outside `runtime_control`).
    pub fn delete_model_files(
        &self,
        model_path: &str,
        current_model_path: &str,
    ) -> Result<(), String> {
        if self.is_running() {
            return Err("Stop fine-tuning before deleting a personal model.".to_string());
        }
        let target = PathBuf::from(model_path.trim());
        if !target.is_file()
            || !target
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
        {
            return Err("Personal model file was not found.".to_string());
        }
        let personal_root = self.personal_models_dir();
        let root_canon = fs::canonicalize(&personal_root)
            .map_err(|_| "Personal models directory does not exist.".to_string())?;
        let target_canon = fs::canonicalize(&target)
            .map_err(|e| format!("Failed to resolve model path: {e}"))?;
        if !target_canon.starts_with(&root_canon) || target_canon == root_canon {
            return Err("Only generated personal models can be deleted here.".to_string());
        }
        if !read_sidecar_personal_info(&target_canon).0 {
            return Err("Only generated personal models with valid metadata can be deleted here.".to_string());
        }
        if !current_model_path.trim().is_empty() {
            if let Ok(active_canon) = fs::canonicalize(current_model_path.trim()) {
                if active_canon == target_canon {
                    return Err(
                        "Cannot delete the currently active model. Switch to another model first."
                            .to_string(),
                    );
                }
            }
        }
        let target_str = strip_win_verbatim_prefix(&target_canon);
        let json_path = target_canon.with_extension("json");
        fs::remove_file(&target_canon)
            .map_err(|e| format!("Failed to remove personal model: {e}"))?;
        let json_err = if json_path.is_file() {
            fs::remove_file(&json_path)
                .err()
                .map(|e| format!("Removed model file, but failed to remove sidecar JSON: {e}"))
        } else {
            None
        };
        {
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref summary) = st.summary {
                if paths_same_file(&summary.out_onnx, &target_str)
                    || summary.out_onnx == model_path.trim()
                {
                    st.summary = None;
                    if st.state == "completed" {
                        st.state = "idle".to_string();
                    }
                }
            }
            st.catalog_gen = st.catalog_gen.wrapping_add(1);
            st.catalog_cache = None;
        }
        if let Some(err) = json_err {
            return Err(err);
        }
        Ok(())
    }

    pub fn delete_model(
        &self,
        model_path: &str,
        current_model_path: &str,
    ) -> Result<Value, String> {
        self.delete_model_files(model_path, current_model_path)?;
        Ok(self.build_status(current_model_path, true))
    }

    /// Irreversibly marks the runner closing, cancels any preparing or active job,
    /// and joins any registered worker thread.
    pub fn close(&self) {
        let handle = {
            let mut worker_slot = self.worker.lock().unwrap_or_else(|e| e.into_inner());
            let mut st = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            st.closing = true;
            if let Some(ref flag) = st.cancel_flag {
                flag.store(true, Ordering::Release);
            }
            worker_slot.take()
        };
        if let Some(h) = handle {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_model::is_release_pair;
    use crate::feature_head::FeatureHead;
    use picoet_personal_lora::onnx_io::{
        encode_f32_b64, write_updated_sidecar, PersonalLoraMeta, SidecarUpdate,
    };

    #[test]
    fn scan_uses_face_capture_created_utc_and_filters_candidates_and_sealed_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let rec_root = tmp.path().join("recordings");
        let older = rec_root.join("zzzz_older_uuid");
        let newer = rec_root.join("0000_newer_uuid");
        let sealed = rec_root.join("session_sealed");
        fs::create_dir_all(&older).unwrap();
        fs::create_dir_all(&newer).unwrap();
        fs::create_dir_all(&sealed).unwrap();

        fs::write(
            older.join("manifest.json"),
            r#"{"session_id":"zzzz_older_uuid","evaluation_only":false,"created_utc":"2026-12-03T09:00:00Z","capture_plan":{"id":"lora_tongue"}}"#,
        )
        .unwrap();
        fs::write(
            newer.join("manifest.json"),
            r#"{"session_id":"0000_newer_uuid","evaluation_only":false,"created_utc":"2026-12-03T11:30:00Z","capture_plan":{"id":"lora_curated"}}"#,
        )
        .unwrap();

        // Include reaction ramp-up (no prompt_candidate), skipped step (no prompt_candidate),
        // and real steady-state prompt_candidate rows matching face_capture.rs output!
        let mut lines = Vec::new();
        for i in 0..4 {
            lines.push(format!(
                r#"{{"image":"images/f{i}.jpg","prompt_id":"neutral","prompt_phase":"hold","prompt_candidate":{{"prompt_id":"neutral","step_index":0}},"source_seq":{i}}}"#
            ));
        }
        // Reaction ramp-up + skipped TongueRoll without prompt_candidate -> MUST be filtered out
        lines.push(r#"{"image":"images/f90.jpg","prompt_id":"TongueDown","prompt_phase":"hold","source_seq":90}"#.to_string());
        lines.push(r#"{"image":"images/f91.jpg","prompt_id":"TongueRoll","prompt_phase":"hold","source_seq":91}"#.to_string());
        for i in 10..14 {
            lines.push(format!(
                r#"{{"image":"images/f{i}.jpg","prompt_id":"TongueDown","prompt_phase":"hold","prompt_candidate":{{"prompt_id":"TongueDown","step_index":1}},"source_seq":{i}}}"#
            ));
        }
        fs::write(older.join("samples.jsonl"), lines.join("\n")).unwrap();
        fs::write(newer.join("samples.jsonl"), lines.join("\n")).unwrap();

        fs::write(
            sealed.join("manifest.json"),
            r#"{"session_id":"session_sealed","evaluation_only":true,"created_utc":"2026-12-03T12:00:00Z"}"#,
        )
        .unwrap();
        fs::write(sealed.join("samples.jsonl"), lines.join("\n")).unwrap();

        let runner = PersonalLoraRunner::with_gpu_hint(tmp.path().to_path_buf(), false);
        let status = runner.refresh("");
        let sessions = status["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        // Must sort newest created_utc first even though "0000_newer_uuid" < "zzzz_older_uuid"
        assert_eq!(sessions[0]["session_id"].as_str(), Some("0000_newer_uuid"));
        assert_eq!(sessions[0]["created_at"].as_str(), Some("2026-12-03T11:30:00Z"));
        assert_eq!(sessions[0]["preset_id"].as_str(), Some("lora_curated"));
        // Only the 8 confirmed prompt_candidate frames counted (not the 2 reaction/skipped frames!)
        assert_eq!(sessions[0]["usable_frames"].as_u64(), Some(8));
        assert_eq!(sessions[0]["unique_steps"].as_u64(), Some(2));
        assert_eq!(sessions[1]["session_id"].as_str(), Some("zzzz_older_uuid"));

        // Sealed archive directly passed to start is rejected
        let err = runner
            .start(
                StartPersonalLoraRequest {
                    session_path: sealed.join("samples.jsonl").to_string_lossy().into_owned(),
                    mode: "tongue6".into(),
                    backend: "cpu".into(),
                    base_model_path: None,
                },
                "",
            )
            .unwrap_err();
        assert!(err.contains("Sealed evaluation archives"), "got: {err}");

        // Path outside recordings directory is rejected
        let outside = tmp.path().join("samples.jsonl");
        fs::write(&outside, lines.join("\n")).unwrap();
        let err_outside = runner
            .start(
                StartPersonalLoraRequest {
                    session_path: outside.to_string_lossy().into_owned(),
                    mode: "tongue6".into(),
                    backend: "cpu".into(),
                    base_model_path: None,
                },
                "",
            )
            .unwrap_err();
        assert!(err_outside.contains("recordings folder"), "got: {err_outside}");
    }

    #[test]
    fn personal_sidecar_bypasses_release_checksum_and_isolates_feature_head_on_kept_epoch0() {
        let tmp = tempfile::tempdir().unwrap();
        let base_onnx = tmp.path().join("pico_mouth50_lite_v2.onnx");
        let base_json = tmp.path().join("pico_mouth50_lite_v2.json");
        fs::write(&base_onnx, b"synthetic-base-onnx").unwrap();

        let base_model_id = crate::default_model::default_model_id();
        let r0 = vec![0.1f32; 384];
        let w_unit = vec![0.01f32; 50 * 384];
        let scale = vec![5.0f32; 50];
        let bias = vec![0.0f32; 50];
        let base_meta = json!({
            "schema": "pico-mouth50-v1",
            "model_id": base_model_id,
            "candidate_only": false,
            "fonc": {
                "embedding_dim": 384,
                "r0_anchor_f32_b64": encode_f32_b64(&r0),
                "cosine_head": {
                    "out_channels": 50,
                    "in_features": 384,
                    "w_unit_f32_b64": encode_f32_b64(&w_unit),
                    "scale_f32_b64": encode_f32_b64(&scale),
                    "bias_f32_b64": encode_f32_b64(&bias),
                }
            }
        });
        fs::write(&base_json, serde_json::to_string_pretty(&base_meta).unwrap()).unwrap();

        let personal_onnx = tmp.path().join("pico_mouth50_personal_tongue6.onnx");
        let personal_json = tmp.path().join("pico_mouth50_personal_tongue6.json");
        // Simulate kept_epoch0: identical ONNX bytes & hash!
        fs::write(&personal_onnx, b"synthetic-base-onnx").unwrap();
        let hash = crate::default_model::file_hash(&personal_onnx).unwrap();

        let pl_meta = PersonalLoraMeta {
            mode: "tongue6".into(),
            base_model_path: base_onnx.to_string_lossy().into_owned(),
            base_onnx_sha256: hash.clone(),
            created_at_utc: "2026-12-03T11:00:00Z".into(),
            kept_epoch0: true,
            best_epoch: 0,
            n_frames: 60,
            backend: "cpu-flex".into(),
        };
        write_updated_sidecar(
            &base_json,
            &personal_json,
            &SidecarUpdate {
                onnx_sha256: &hash,
                note: "personal test",
                r0_anchor: &r0,
                r0_source: "personal_user_rest_n10",
                w_unit: &w_unit,
                scale: &scale,
                bias: &bias,
                personal_lora: Some(&pl_meta),
            },
        )
        .unwrap();

        let sidecar: Value =
            serde_json::from_str(&fs::read_to_string(&personal_json).unwrap()).unwrap();
        // Browse / select_model must NOT fail with release checksum mismatch
        assert_eq!(is_release_pair(&personal_onnx, &sidecar).unwrap(), false);
        let personal_id = sidecar["model_id"].as_str().unwrap().to_string();
        assert!(personal_id.contains(":personal:"), "got: {personal_id}");

        // Existing base calibration profile at tongue-head-{hash}.json must NOT be quarantined when
        // loading the kept_epoch0 personal model with the same ONNX hash!
        let base_profile_path = tmp.path().join(format!("tongue-head-{hash}.json"));
        fs::write(&base_profile_path, r#"{"version":2,"sentinel":"base"}"#).unwrap();
        let head =
            FeatureHead::load_lenient(tmp.path().to_path_buf(), personal_id, hash.clone(), 384)
                .unwrap();
        assert!(!head.active());
        assert!(base_profile_path.is_file(), "base calibration file was quarantined!");
        assert!(!base_profile_path.with_extension("json.corrupt").exists());
    }

    #[test]
    fn concurrent_status_and_invalidate_cache_never_panics() {
        let tmp = tempfile::tempdir().unwrap();
        let runner = Arc::new(PersonalLoraRunner::with_gpu_hint(
            tmp.path().to_path_buf(),
            false,
        ));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let r = Arc::clone(&runner);
            handles.push(thread::spawn(move || {
                for _ in 0..40 {
                    let s = r.status("");
                    assert_eq!(s["available"].as_bool(), Some(true));
                }
            }));
        }
        for _ in 0..2 {
            let r = Arc::clone(&runner);
            handles.push(thread::spawn(move || {
                for _ in 0..40 {
                    r.invalidate_cache();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    }

    #[test]
    fn delete_model_blocks_outside_personal_dir_and_active_model() {
        let tmp = tempfile::tempdir().unwrap();
        let personal_dir = tmp.path().join("models").join("personal");
        let base_dir = tmp.path().join("models").join("mouth50-lite-v2");
        fs::create_dir_all(&personal_dir).unwrap();
        fs::create_dir_all(&base_dir).unwrap();

        let base_onnx = base_dir.join("pico_mouth50_lite_v2.onnx");
        fs::write(&base_onnx, b"base").unwrap();

        let personal_onnx = personal_dir.join("pico_mouth50_personal_tongue6_20261203.onnx");
        let personal_json = personal_onnx.with_extension("json");
        fs::write(&personal_onnx, b"personal").unwrap();
        fs::write(&personal_json, r#"{"personal_lora":{"mode":"tongue6"}}"#).unwrap();

        let runner = PersonalLoraRunner::with_gpu_hint(tmp.path().to_path_buf(), false);

        let err_outside = runner
            .delete_model(&base_onnx.to_string_lossy(), "")
            .unwrap_err();
        assert!(err_outside.contains("Only generated personal models"));
        assert!(base_onnx.is_file());

        let active_str = personal_onnx.to_string_lossy().into_owned();
        let err_active = runner.delete_model(&active_str, &active_str).unwrap_err();
        assert!(err_active.contains("currently active model"));
        assert!(personal_onnx.is_file());

        runner.delete_model(&active_str, "").unwrap();
        assert!(!personal_onnx.exists());
        assert!(!personal_json.exists());
    }

    #[test]
    fn release_id_conflict_rejected_and_close_blocks_start_and_delete_requires_personal_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let fake_onnx = tmp.path().join("fake.onnx");
        fs::write(&fake_onnx, b"tampered").unwrap();

        // A sidecar with the official release model_id + "personal_lora": null must ERROR, never downgrade!
        let conflicting = json!({
            "model_id": crate::default_model::default_model_id(),
            "candidate_only": false,
            "personal_lora": Value::Null,
        });
        assert!(
            is_release_pair(&fake_onnx, &conflicting).is_err(),
            "release model_id with personal_lora key must not silently downgrade"
        );

        // delete_model_files must refuse an .onnx inside personal dir lacking a valid personal_lora object sidecar.
        let personal_dir = tmp.path().join("models").join("personal");
        fs::create_dir_all(&personal_dir).unwrap();
        let rogue = personal_dir.join("rogue.onnx");
        fs::write(&rogue, b"rogue").unwrap();
        let runner = PersonalLoraRunner::with_gpu_hint(tmp.path().to_path_buf(), false);
        assert!(runner
            .delete_model_files(&rogue.to_string_lossy(), "")
            .is_err());
        assert!(rogue.is_file());

        // After close(), prepare_start must refuse to start new jobs.
        runner.close();
        let err = runner
            .prepare_start(
                StartPersonalLoraRequest {
                    session_path: String::new(),
                    mode: "tongue6".into(),
                    backend: "cpu".into(),
                    base_model_path: None,
                },
                "",
            )
            .err()
            .unwrap();
        assert!(err.contains("shutting down"), "unexpected err: {err}");
    }
}
