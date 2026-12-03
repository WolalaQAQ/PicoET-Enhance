//! Pure-Rust local personal LoRA fine-tuning runner and model/recording catalog for PC Studio.

use crate::face_model::enumerate_gpu_adapters;
use chrono::Utc;
use picoet_personal_lora::onnx_io::validate_compatible_base_onnx;
use picoet_personal_lora::supervision::{inspect_capture_jsonl, load_capture_jsonl, FinetuneMode};
use picoet_personal_lora::train::{
    finetune_and_export_with_hooks, FinetuneConfig, FinetuneHooks, FinetuneProgress, TrainSummary,
    CANCELLED_ERR_MSG,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const CATALOG_CACHE_TTL: Duration = Duration::from_secs(2);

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

struct CachedCatalog {
    refreshed_at: Instant,
    for_model_path: String,
    sessions: Vec<RecordingSessionSummary>,
    models: Vec<PersonalModelEntry>,
    base_model: BaseModelStatus,
    active_is_personal: bool,
    active_base_model_path: Option<String>,
}

struct RunnerInner {
    job_id: u64,
    running: bool,
    state: String,
    mode: Option<String>,
    backend_req: Option<String>,
    session_path: Option<String>,
    progress: Option<FinetuneProgress>,
    summary: Option<TrainSummary>,
    error: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
    catalog_cache: Option<CachedCatalog>,
    has_hardware_gpu: bool,
}

impl RunnerInner {
    fn new(has_hardware_gpu: bool) -> Self {
        Self {
            job_id: 0,
            running: false,
            state: "idle".to_string(),
            mode: None,
            backend_req: None,
            session_path: None,
            progress: None,
            summary: None,
            error: None,
            cancel_flag: None,
            worker: None,
            catalog_cache: None,
            has_hardware_gpu,
        }
    }
}

pub struct PersonalLoraRunner {
    data_dir: PathBuf,
    inner: Arc<Mutex<RunnerInner>>,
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
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().map(|g| g.running).unwrap_or(false)
    }

    pub fn invalidate_cache(&self) {
        if let Ok(mut st) = self.inner.lock() {
            st.catalog_cache = None;
        }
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

    fn resolve_base_model(&self, current_model_path: &str, explicit: Option<&str>) -> (BaseModelStatus, bool, Option<String>) {
        let current_trimmed = current_model_path.trim();
        let mut active_is_personal = false;
        let mut active_base_model_path: Option<String> = None;

        if !current_trimmed.is_empty() {
            let p = Path::new(current_trimmed);
            let j = p.with_extension("json");
            if let Ok(info) = validate_compatible_base_onnx(p, &j) {
                active_is_personal = info.is_personal_lora;
                active_base_model_path = info.recorded_base_model_path.clone();
            }
        }

        // 1. Explicit override if provided
        if let Some(exp) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            let p = Path::new(exp);
            let j = p.with_extension("json");
            return match validate_compatible_base_onnx(p, &j) {
                Ok(_) => (
                    BaseModelStatus {
                        path: exp.to_string(),
                        compatible: true,
                        from_personal_parent: false,
                        error: None,
                    },
                    active_is_personal,
                    active_base_model_path,
                ),
                Err(e) => (
                    BaseModelStatus {
                        path: exp.to_string(),
                        compatible: false,
                        from_personal_parent: false,
                        error: Some(e.to_string()),
                    },
                    active_is_personal,
                    active_base_model_path,
                ),
            };
        }

        // 2. If active model is already a personal fine-tuned model, fine-tune from its original base model
        if active_is_personal {
            if let Some(ref orig_base) = active_base_model_path {
                let p = Path::new(orig_base);
                let j = p.with_extension("json");
                if validate_compatible_base_onnx(p, &j).is_ok() {
                    return (
                        BaseModelStatus {
                            path: orig_base.clone(),
                            compatible: true,
                            from_personal_parent: true,
                            error: None,
                        },
                        active_is_personal,
                        active_base_model_path,
                    );
                }
            }
        }

        // 3. Active model directly if compatible
        if !current_trimmed.is_empty() {
            let p = Path::new(current_trimmed);
            let j = p.with_extension("json");
            match validate_compatible_base_onnx(p, &j) {
                Ok(_) => {
                    return (
                        BaseModelStatus {
                            path: current_trimmed.to_string(),
                            compatible: true,
                            from_personal_parent: false,
                            error: None,
                        },
                        active_is_personal,
                        active_base_model_path,
                    );
                }
                Err(active_err) => {
                    // Fall back to installed default Lite v2 if present on disk
                    let def_onnx = self.default_lite_model_path();
                    let def_json = def_onnx.with_extension("json");
                    if validate_compatible_base_onnx(&def_onnx, &def_json).is_ok() {
                        return (
                            BaseModelStatus {
                                path: def_onnx.to_string_lossy().into_owned(),
                                compatible: true,
                                from_personal_parent: false,
                                error: None,
                            },
                            active_is_personal,
                            active_base_model_path,
                        );
                    }
                    return (
                        BaseModelStatus {
                            path: current_trimmed.to_string(),
                            compatible: false,
                            from_personal_parent: false,
                            error: Some(active_err.to_string()),
                        },
                        active_is_personal,
                        active_base_model_path,
                    );
                }
            }
        }

        // 4. Default Lite v2 installed in data_dir
        let def_onnx = self.default_lite_model_path();
        let def_json = def_onnx.with_extension("json");
        if validate_compatible_base_onnx(&def_onnx, &def_json).is_ok() {
            return (
                BaseModelStatus {
                    path: def_onnx.to_string_lossy().into_owned(),
                    compatible: true,
                    from_personal_parent: false,
                    error: None,
                },
                active_is_personal,
                active_base_model_path,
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
            active_base_model_path,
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
            let manifest_path = dir.join("manifest.json");
            let manifest: Option<Value> = fs::read_to_string(&manifest_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
            // Never allow sealed evaluation-only sessions in fine-tuning
            if manifest
                .as_ref()
                .and_then(|m| m.get("evaluation_only"))
                .and_then(|v| v.as_bool())
                == Some(true)
            {
                continue;
            }
            let Ok(info) = inspect_capture_jsonl(&samples_jsonl) else {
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
                .and_then(|p| p.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created_at = manifest
                .as_ref()
                .and_then(|m| m.get("started_at").or_else(|| m.get("created_at")))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            out.push(RecordingSessionSummary {
                session_id,
                path: samples_jsonl.to_string_lossy().into_owned(),
                dir: dir.to_string_lossy().into_owned(),
                preset_id,
                created_at,
                usable_frames: info.total_usable_frames,
                unique_steps: info.unique_steps,
                has_neutral: info.has_neutral,
                suggested_mode: info.suggested_mode,
            });
        }
        // Newest first (by created_at / directory name)
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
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
            let pl = meta.get("personal_lora");
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let path_str = path.to_string_lossy().into_owned();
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
                    .unwrap_or("")
                    .to_string(),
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
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.name.cmp(&a.name))
        });
        out
    }

    fn build_status(&self, current_model_path: &str, force_scan: bool) -> Value {
        let need_scan = {
            let st = self.inner.lock().unwrap();
            match &st.catalog_cache {
                Some(c)
                    if !force_scan
                        && c.for_model_path == current_model_path
                        && c.refreshed_at.elapsed() < CATALOG_CACHE_TTL =>
                {
                    false
                }
                _ => true,
            }
        };

        if need_scan {
            let sessions = self.scan_recordings();
            let models = self.scan_personal_models(current_model_path);
            let (base_model, active_is_personal, active_base_model_path) =
                self.resolve_base_model(current_model_path, None);
            let mut st = self.inner.lock().unwrap();
            st.catalog_cache = Some(CachedCatalog {
                refreshed_at: Instant::now(),
                for_model_path: current_model_path.to_string(),
                sessions,
                models,
                base_model,
                active_is_personal,
                active_base_model_path,
            });
        }

        let st = self.inner.lock().unwrap();
        let cache = st.catalog_cache.as_ref().unwrap();
        json!({
            "available": true,
            "running": st.running,
            "state": st.state,
            "mode": st.mode,
            "backend_req": st.backend_req,
            "session_path": st.session_path,
            "progress": st.progress,
            "summary": st.summary,
            "error": st.error,
            "has_hardware_gpu": st.has_hardware_gpu,
            "base_model": cache.base_model,
            "active_is_personal": cache.active_is_personal,
            "active_base_model_path": cache.active_base_model_path,
            "sessions": cache.sessions,
            "models": cache.models,
        })
    }

    pub fn status(&self, current_model_path: &str) -> Value {
        self.build_status(current_model_path, false)
    }

    pub fn refresh(&self, current_model_path: &str) -> Value {
        self.build_status(current_model_path, true)
    }

    pub fn start(
        &self,
        req: StartPersonalLoraRequest,
        current_model_path: &str,
    ) -> Result<Value, String> {
        let mode = FinetuneMode::parse(req.mode.trim()).map_err(|e| e.to_string())?;
        let backend_req = match req.backend.trim() {
            "auto" | "wgpu" | "cpu" => req.backend.trim().to_string(),
            other => {
                return Err(format!(
                    "Unsupported compute backend '{other}' (expected auto, wgpu, or cpu)"
                ))
            }
        };

        let session_path = PathBuf::from(req.session_path.trim());
        if !session_path.is_file() {
            return Err("Select a recorded expression session before starting fine-tuning.".to_string());
        }
        // Reject sealed evaluation-only sessions
        if let Some(parent) = session_path.parent() {
            let manifest_path = parent.join("manifest.json");
            if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(m) = serde_json::from_str::<Value>(&raw) {
                    if m.get("evaluation_only").and_then(|v| v.as_bool()) == Some(true) {
                        return Err(
                            "Sealed evaluation archives cannot be used for personal fine-tuning."
                                .to_string(),
                        );
                    }
                }
            }
        }
        let inspection = inspect_capture_jsonl(&session_path).map_err(|e| e.to_string())?;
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

        let (base_status, _, _) =
            self.resolve_base_model(current_model_path, req.base_model_path.as_deref());
        if !base_status.compatible {
            return Err(base_status.error.unwrap_or_else(|| {
                "Incompatible model for personal fine-tuning (Lite v2 required).".to_string()
            }));
        }
        let base_onnx = PathBuf::from(&base_status.path);
        let base_json = base_onnx.with_extension("json");

        // Reap any previous finished worker before starting a new job
        let prev_worker = {
            let mut st = self.inner.lock().unwrap();
            if st.running {
                return Err("Personal model fine-tuning is already running.".to_string());
            }
            st.worker.take()
        };
        if let Some(h) = prev_worker {
            let _ = h.join();
        }

        let now_utc = Utc::now();
        let stamp = now_utc.format("%Y%m%d_%H%M%S").to_string();
        let created_at_utc = now_utc.to_rfc3339();
        let out_dir = self.personal_models_dir();
        let out_onnx = out_dir.join(format!(
            "pico_mouth50_personal_{}_{stamp}.onnx",
            mode.as_str()
        ));

        let max_per_step = match mode {
            FinetuneMode::Tongue6 => 15,
            FinetuneMode::Curated24 => 12,
            FinetuneMode::All50 => 10,
        };
        let cfg = FinetuneConfig {
            mode: mode.as_str().to_string(),
            ..Default::default()
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let inner_arc = Arc::clone(&self.inner);
        let has_hw_gpu;
        let job_id;
        {
            let mut st = self.inner.lock().unwrap();
            if st.running {
                return Err("Personal model fine-tuning is already running.".to_string());
            }
            st.job_id = st.job_id.wrapping_add(1);
            job_id = st.job_id;
            has_hw_gpu = st.has_hardware_gpu;
            st.running = true;
            st.state = "running".to_string();
            st.mode = Some(mode.as_str().to_string());
            st.backend_req = Some(backend_req.clone());
            st.session_path = Some(session_path.to_string_lossy().into_owned());
            st.progress = Some(FinetuneProgress {
                phase: "loading".to_string(),
                epoch: 0,
                total_epochs: cfg.epochs,
                backend: backend_req.clone(),
                n_frames: inspection.total_usable_frames,
                ep0_score: None,
                best_score: None,
                best_epoch: 0,
                elapsed_s: 0.0,
            });
            st.summary = None;
            st.error = None;
            st.cancel_flag = Some(Arc::clone(&cancel_flag));
            st.catalog_cache = None;

            let cancel_for_worker = Arc::clone(&cancel_flag);
            let inner_for_progress = Arc::clone(&inner_arc);
            let base_record = base_status.path.clone();
            let note = format!(
                "Personal fine-tuned model ({}, {} frames max/step)",
                mode.as_str(),
                max_per_step
            );

            let handle = thread::Builder::new()
                .name("personal-lora-finetune".to_string())
                .spawn(move || {
                    let progress_cb = Arc::new(move |prog: FinetuneProgress| {
                        if let Ok(mut g) = inner_for_progress.lock() {
                            if g.job_id == job_id {
                                g.progress = Some(prog);
                            }
                        }
                    });
                    let hooks = FinetuneHooks {
                        cancel: Some(Arc::clone(&cancel_for_worker)),
                        on_progress: Some(progress_cb),
                        allow_wgpu: Some(has_hw_gpu),
                        base_model_path_record: Some(base_record),
                        created_at_utc: Some(created_at_utc),
                    };

                    let res: Result<TrainSummary, String> = (|| {
                        if cancel_for_worker.load(Ordering::Acquire) {
                            return Err(CANCELLED_ERR_MSG.to_string());
                        }
                        let dataset = load_capture_jsonl(&session_path, max_per_step)
                            .map_err(|e| e.to_string())?;
                        finetune_and_export_with_hooks(
                            &base_onnx,
                            &base_json,
                            &dataset,
                            &out_onnx,
                            &cfg,
                            &backend_req,
                            &note,
                            &hooks,
                        )
                        .map_err(|e| e.to_string())
                    })();

                    if let Ok(mut g) = inner_arc.lock() {
                        if g.job_id != job_id {
                            return;
                        }
                        g.running = false;
                        g.cancel_flag = None;
                        g.catalog_cache = None;
                        match res {
                            Ok(summary) => {
                                g.state = "completed".to_string();
                                g.summary = Some(summary);
                                g.error = None;
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                if cancel_for_worker.load(Ordering::Acquire)
                                    || msg.contains(CANCELLED_ERR_MSG)
                                {
                                    g.state = "cancelled".to_string();
                                    g.error = None;
                                } else {
                                    g.state = "failed".to_string();
                                    g.error = Some(msg);
                                }
                            }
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

            st.worker = Some(handle);
        }

        Ok(self.build_status(current_model_path, true))
    }

    pub fn cancel(&self, current_model_path: &str) -> Value {
        let worker = {
            let mut st = self.inner.lock().unwrap();
            if let Some(ref flag) = st.cancel_flag {
                flag.store(true, Ordering::Release);
            }
            if st.running {
                st.state = "cancelling".to_string();
                st.worker.take()
            } else {
                None
            }
        };
        if let Some(h) = worker {
            let _ = h.join();
        }
        self.build_status(current_model_path, true)
    }

    pub fn delete_model(
        &self,
        model_path: &str,
        current_model_path: &str,
    ) -> Result<Value, String> {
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
        let json_path = target_canon.with_extension("json");
        fs::remove_file(&target_canon)
            .map_err(|e| format!("Failed to remove personal model: {e}"))?;
        if json_path.is_file() {
            let _ = fs::remove_file(&json_path);
        }
        self.invalidate_cache();
        Ok(self.build_status(current_model_path, true))
    }

    pub fn close(&self) {
        let worker = {
            let mut st = self.inner.lock().unwrap();
            if let Some(ref flag) = st.cancel_flag {
                flag.store(true, Ordering::Release);
            }
            st.worker.take()
        };
        if let Some(h) = worker {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_skips_sealed_evaluation_archives_and_lists_valid_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let rec_root = tmp.path().join("recordings");
        let good = rec_root.join("session_good");
        let sealed = rec_root.join("session_sealed");
        fs::create_dir_all(&good).unwrap();
        fs::create_dir_all(&sealed).unwrap();

        fs::write(
            good.join("manifest.json"),
            r#"{"session_id":"session_good","evaluation_only":false,"started_at":"2026-12-03T10:00:00Z","capture_plan":{"id":"lora_tongue"}}"#,
        )
        .unwrap();
        let mut lines = Vec::new();
        for i in 0..5 {
            lines.push(format!(
                r#"{{"image":"images/f{i}.jpg","prompt_id":"neutral","prompt_phase":"hold","source_seq":{i}}}"#
            ));
        }
        for i in 5..10 {
            lines.push(format!(
                r#"{{"image":"images/f{i}.jpg","prompt_id":"TongueDown","prompt_phase":"hold","source_seq":{i}}}"#
            ));
        }
        fs::write(good.join("samples.jsonl"), lines.join("\n")).unwrap();

        fs::write(
            sealed.join("manifest.json"),
            r#"{"session_id":"session_sealed","evaluation_only":true,"started_at":"2026-12-03T11:00:00Z"}"#,
        )
        .unwrap();
        fs::write(sealed.join("samples.jsonl"), lines.join("\n")).unwrap();

        let runner = PersonalLoraRunner::with_gpu_hint(tmp.path().to_path_buf(), false);
        let status = runner.refresh("");
        let sessions = status["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0]["session_id"].as_str(), Some("session_good"));
        assert_eq!(sessions[0]["usable_frames"].as_u64(), Some(10));
        assert_eq!(sessions[0]["has_neutral"].as_bool(), Some(true));
        assert_eq!(sessions[0]["suggested_mode"].as_str(), Some("tongue6"));

        // Attempting to start directly on sealed archive is rejected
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

        // Cannot delete base model outside models/personal
        let err_outside = runner
            .delete_model(&base_onnx.to_string_lossy(), "")
            .unwrap_err();
        assert!(err_outside.contains("Only generated personal models"));
        assert!(base_onnx.is_file());

        // Cannot delete currently active personal model
        let active_str = personal_onnx.to_string_lossy().into_owned();
        let err_active = runner.delete_model(&active_str, &active_str).unwrap_err();
        assert!(err_active.contains("currently active model"));
        assert!(personal_onnx.is_file());

        // Deleting inactive personal model removes both .onnx and .json
        runner.delete_model(&active_str, "").unwrap();
        assert!(!personal_onnx.exists());
        assert!(!personal_json.exists());
    }
}
