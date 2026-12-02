//! ONNX Runtime model loading and inference for Face50, MouthLink, and Segmentation models.
//!
//! Exact Rust port of `pc-studio/face_model.py`, `pc-studio/mouthlink.py`,
//! and the ONNX Runtime path of `pc-studio/model.py`, using `ort` 2.0.0-rc.15
//! (`load-dynamic` + `api-17` + `directml`/`cuda`/`openvino`).

use crate::face_schema::{channel_index, CHANNELS as FACE_CHANNELS, SCHEMA};
use crate::personalization::WizardFrameRaw;
use crate::state::RawTongueInput;
use ort::environment::Environment;
use ort::ep::{self, ArbitrarilyConfigurableExecutionProvider, ExecutionProviderDispatch};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionOutputs};
use ort::value::{TensorElementType, TensorRef, ValueType};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::ffi::CStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

pub const REFERENCE_HEAD: &str = "04fe68ac88e8c1fcaf504eba8223ebf33c629d93";
pub const SEGMENTATION_CALIBRATION: (f64, f64, f64) = (0.33, 0.66, 1.11);
pub const MOUTHLINK_CHANNELS: [(&str, &str); 6] = [
    ("out", "TongueOut"),
    ("left", "TongueLeft"),
    ("right", "TongueRight"),
    ("up", "TongueUp"),
    ("down", "TongueDown"),
    ("roll", "TongueRoll"),
];

const PRECISION_BITS: u32 = 32 - 8 - 2; // 22-bit fixed-point coefficients matching Pillow ImagingResample.c

static ORT_ENV: Mutex<Option<Environment>> = Mutex::new(None);

fn provider_name(device: &str) -> Option<&'static str> {
    match device {
        "cuda" => Some("CUDAExecutionProvider"),
        "dml" => Some("DmlExecutionProvider"),
        "openvino" => Some("OpenVINOExecutionProvider"),
        "cpu" => Some("CPUExecutionProvider"),
        _ => None,
    }
}

fn default_ort_dylib_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "onnxruntime.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libonnxruntime.dylib"
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        "libonnxruntime.so"
    }
}

/// Resolve the candidate dynamic library search list for `onnxruntime`.
/// Search order:
/// 1. `ORT_DYLIB_PATH` env var
/// 2. `<exe_dir>/onnxruntime.dll`
/// 3. `<exe_dir>/../onnxruntime.dll`
/// 4. Windows dev fallback: `CONDA_PREFIX/Lib/site-packages/onnxruntime/capi/onnxruntime.dll`
/// 5. Standard PATH / OS loader lookup (`onnxruntime.dll`)
pub fn resolve_ort_dylib_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let dylib_name = default_ort_dylib_filename();

    if let Ok(env_path) = std::env::var("ORT_DYLIB_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let direct = exe_dir.join(dylib_name);
            if direct.is_file() {
                out.push(direct);
            }
            if let Some(parent_dir) = exe_dir.parent() {
                let parent_candidate = parent_dir.join(dylib_name);
                if parent_candidate.is_file() {
                    out.push(parent_candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    if let Ok(conda_prefix) = std::env::var("CONDA_PREFIX") {
        let trimmed = conda_prefix.trim();
        if !trimmed.is_empty() {
            let conda_dll = PathBuf::from(trimmed)
                .join("Lib")
                .join("site-packages")
                .join("onnxruntime")
                .join("capi")
                .join(dylib_name);
            if conda_dll.is_file() {
                out.push(conda_dll);
            }
        }
    }

    out.push(PathBuf::from(dylib_name));
    out
}

#[cfg(windows)]
fn preload_sibling_directml_dll(ort_candidate: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let Some(dir) = ort_candidate.parent() else {
        return;
    };
    let dml = dir.join("DirectML.dll");
    if !dml.is_file() {
        return;
    }
    let wide: Vec<u16> = dml
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = LoadLibraryW(wide.as_ptr());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrtLoadFailureKind {
    Missing,
    MissingDependency,
    Incompatible,
    Other,
}

fn extract_dlopen_os_code(err: &dyn std::error::Error) -> Option<i32> {
    let src = err.source()?;
    if let Some(io_err) = src.downcast_ref::<std::io::Error>() {
        if let Some(code) = io_err.raw_os_error() {
            return Some(code);
        }
    }
    // libloading 0.9 WindowsError formats its raw i32 error code in Debug output.
    format!("{src:?}").trim().parse::<i32>().ok()
}

fn classify_ort_load_error(err: &ort::LoadDynamicError, exists: bool) -> (OrtLoadFailureKind, String) {
    match err {
        ort::LoadDynamicError::MissingApi { .. }
        | ort::LoadDynamicError::InvalidVersionString
        | ort::LoadDynamicError::BadVersion { .. } => {
            (OrtLoadFailureKind::Incompatible, err.to_string())
        }
        ort::LoadDynamicError::Dlopen { error, .. } => {
            let detail = match std::error::Error::source(error) {
                Some(src) => format!("{err} ({src})"),
                None => err.to_string(),
            };
            if !exists {
                return (OrtLoadFailureKind::Missing, detail);
            }
            let kind = match extract_dlopen_os_code(error) {
                Some(126) => OrtLoadFailureKind::MissingDependency,
                Some(193 | 127) => OrtLoadFailureKind::Incompatible,
                _ => OrtLoadFailureKind::Other,
            };
            (kind, detail)
        }
    }
}

/// Initialize the process-global ONNX Runtime environment at most once safely.
pub fn ensure_ort_environment() -> Result<Environment, String> {
    let mut guard = ORT_ENV.lock().unwrap();
    if let Some(ref env) = *guard {
        return Ok(env.clone());
    }

    let candidates = resolve_ort_dylib_candidates();
    let mut errors = Vec::new();
    let mut found_existing_dll = false;
    let mut existing_dll_missing_dep = false;
    let mut existing_dll_incompatible = false;
    for candidate in candidates {
        let exists = candidate.is_file();
        if exists {
            found_existing_dll = true;
            #[cfg(windows)]
            preload_sibling_directml_dll(&candidate);
        }
        match ort::init_from(&candidate) {
            Ok(builder) => {
                let env = builder
                    .with_name("picoet-pc-studio")
                    .with_telemetry(false)
                    .build()
                    .map_err(|e| format!("Failed to initialize ONNX Runtime environment: {e}"))?;
                *guard = Some(env.clone());
                return Ok(env);
            }
            Err(err) => {
                let (kind, detail) = classify_ort_load_error(&err, exists);
                match kind {
                    OrtLoadFailureKind::MissingDependency => existing_dll_missing_dep = true,
                    OrtLoadFailureKind::Incompatible => existing_dll_incompatible = true,
                    OrtLoadFailureKind::Missing | OrtLoadFailureKind::Other => {}
                }
                errors.push(format!("{}: {detail}", candidate.display()));
            }
        }
    }
    if existing_dll_missing_dep {
        Err(format!(
            "ONNX Runtime DLL was found but failed to load (likely missing Microsoft Visual C++ 2015-2022 Redistributable x64 14.44+; tried: {})",
            errors.join("; ")
        ))
    } else if existing_dll_incompatible {
        Err(format!(
            "ONNX Runtime DLL was found but failed to load (incompatible architecture or ORT API version; tried: {})",
            errors.join("; ")
        ))
    } else if found_existing_dll {
        Err(format!(
            "ONNX Runtime DLL was found but failed to load (tried: {})",
            errors.join("; ")
        ))
    } else {
        Err(format!(
            "Unable to load ONNX Runtime dynamic library (tried: {})",
            errors.join("; ")
        ))
    }
}

/// Query all execution providers compiled into the loaded ONNX Runtime library.
pub fn available_ort_providers() -> Result<Vec<String>, String> {
    let _env = ensure_ort_environment()?;
    let api = ort::api();
    let mut providers: *mut *mut core::ffi::c_char = core::ptr::null_mut();
    let mut num_providers: core::ffi::c_int = 0;
    let status = unsafe { (api.GetAvailableProviders)(&mut providers, &mut num_providers) };
    if !status.0.is_null() {
        let msg = unsafe { CStr::from_ptr((api.GetErrorMessage)(status.0)) }
            .to_string_lossy()
            .into_owned();
        unsafe { (api.ReleaseStatus)(status.0) };
        return Err(format!("GetAvailableProviders failed: {msg}"));
    }
    if providers.is_null() || num_providers <= 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(num_providers as usize);
    for i in 0..num_providers {
        let cstr = unsafe { CStr::from_ptr(*providers.offset(i as isize)) };
        out.push(cstr.to_string_lossy().into_owned());
    }
    let release_status = unsafe { (api.ReleaseAvailableProviders)(providers, num_providers) };
    if !release_status.0.is_null() {
        unsafe { (api.ReleaseStatus)(release_status.0) };
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// DirectML / DXGI GPU adapter enumeration & ORT session tuning options
// ---------------------------------------------------------------------------

/// Metadata for a DirectML-compatible Windows DXGI GPU adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuAdapterInfo {
    pub id: i32,
    pub name: String,
    pub vendor_id: u32,
    pub vram_mb: u64,
    pub is_integrated: bool,
    pub is_software: bool,
}

/// Optional ORT execution tuning passed when loading a model session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLoadOptions {
    /// DirectML DXGI adapter index (`0` = primary adapter, `-1` = auto-select first hardware adapter).
    pub gpu_device_id: i32,
    /// Configured CPU intra-op thread count (`0` = auto when running on CPUExecutionProvider).
    pub cpu_threads: u32,
    /// Optional data directory for personal calibration profiles (defaults to `config::resolve_data_dir()`).
    pub data_dir: Option<PathBuf>,
}

impl Default for SessionLoadOptions {
    fn default() -> Self {
        Self {
            gpu_device_id: -1,
            cpu_threads: 0,
            data_dir: None,
        }
    }
}

/// Resolve ORT intra-op thread count for a given execution target.
///
/// - For `cpu`: uses explicit `configured_cpu_threads` when > 0, otherwise
///   `min(4, max(2, logical_cpus / 2))` so CPU inference scales without saturating VRChat.
/// - For GPU providers (`dml`/`cuda`/`openvino`): keeps `1` intra-op thread so CPU helper ops
///   do not spawn extra worker threads.
pub fn resolve_intra_threads(
    target_device: &str,
    configured_cpu_threads: u32,
    logical_cpus: usize,
) -> usize {
    if target_device == "cpu" {
        if configured_cpu_threads > 0 {
            configured_cpu_threads as usize
        } else {
            (logical_cpus / 2).clamp(2, 4)
        }
    } else {
        1
    }
}

/// Resolve the effective DirectML `device_id` (`-1` selects the first non-software DXGI adapter).
pub fn resolve_dml_device_id(configured: i32, adapters: &[GpuAdapterInfo]) -> i32 {
    if configured >= 0 {
        return configured;
    }
    adapters
        .iter()
        .find(|a| !a.is_software)
        .or_else(|| adapters.first())
        .map(|a| a.id)
        .unwrap_or(0)
}

/// Classify a DXGI adapter entry into `GpuAdapterInfo`.
pub fn classify_gpu_adapter(
    id: i32,
    name: String,
    vendor_id: u32,
    dedicated_video_memory_bytes: u64,
    flags: u32,
) -> GpuAdapterInfo {
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    const VENDOR_MICROSOFT: u32 = 0x1414;
    const VENDOR_NVIDIA: u32 = 0x10DE;
    const VENDOR_AMD: u32 = 0x1002;
    const VENDOR_INTEL: u32 = 0x8086;
    const VENDOR_QUALCOMM_A: u32 = 0x4D4F;
    const VENDOR_QUALCOMM_B: u32 = 0x5143;

    let vram_mb = dedicated_video_memory_bytes / (1024 * 1024);
    let known_hw_vendor = matches!(
        vendor_id,
        VENDOR_NVIDIA | VENDOR_AMD | VENDOR_INTEL | VENDOR_QUALCOMM_A | VENDOR_QUALCOMM_B
    );
    let is_software = (flags & DXGI_ADAPTER_FLAG_SOFTWARE) != 0
        || vendor_id == VENDOR_MICROSOFT
        || (!known_hw_vendor && vram_mb == 0);
    let is_integrated = if is_software {
        false
    } else {
        let lower = name.to_ascii_lowercase();
        match vendor_id {
            VENDOR_NVIDIA => false,
            VENDOR_INTEL => {
                vram_mb <= 1024
                    || (vram_mb <= 4096
                        && (lower.contains("uhd")
                            || lower.contains("iris")
                            || lower.contains("hd graphics")))
            }
            VENDOR_AMD => {
                vram_mb <= 1024
                    || (vram_mb <= 4096
                        && (lower.contains("radeon(tm) graphics")
                            || lower.contains("radeon graphics")
                            || lower.contains("610m")
                            || lower.contains("660m")
                            || lower.contains("680m")
                            || lower.contains("740m")
                            || lower.contains("760m")
                            || lower.contains("780m")
                            || lower.contains("880m")
                            || lower.contains("890m")
                            || (lower.contains("vega")
                                && !lower.contains("rx vega")
                                && !lower.contains("frontier"))))
            }
            VENDOR_QUALCOMM_A | VENDOR_QUALCOMM_B => true,
            _ => false,
        }
    };

    GpuAdapterInfo {
        id,
        name,
        vendor_id,
        vram_mb,
        is_integrated,
        is_software,
    }
}

/// Filter raw DXGI adapters so software WARP adapters are omitted unless no hardware GPU exists,
/// while preserving each adapter's original DXGI index (`id`) for DirectML `with_device_id`.
pub fn filter_gpu_adapters(raw: Vec<GpuAdapterInfo>) -> Vec<GpuAdapterInfo> {
    let hardware: Vec<GpuAdapterInfo> = raw.iter().filter(|a| !a.is_software).cloned().collect();
    if !hardware.is_empty() {
        hardware
    } else {
        raw
    }
}

/// Enumerate raw DXGI adapters (including software/virtual adapters) with original DXGI indices.
#[cfg(windows)]
fn enumerate_raw_gpu_adapters() -> Vec<GpuAdapterInfo> {
    use core::ffi::c_void;
    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct DxgiAdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        adapter_luid_low: u32,
        adapter_luid_high: i32,
        flags: u32,
    }

    #[repr(C)]
    struct IdxgiFactory1Vtbl {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        set_private_data: *const c_void,
        set_private_data_interface: *const c_void,
        get_private_data: *const c_void,
        get_parent: *const c_void,
        enum_adapters: *const c_void,
        make_window_association: *const c_void,
        get_window_association: *const c_void,
        create_swap_chain: *const c_void,
        create_software_adapter: *const c_void,
        enum_adapters1: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IdxgiAdapter1Vtbl {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        set_private_data: *const c_void,
        set_private_data_interface: *const c_void,
        get_private_data: *const c_void,
        get_parent: *const c_void,
        enum_outputs: *const c_void,
        get_desc: *const c_void,
        check_interface_support: *const c_void,
        get_desc1: unsafe extern "system" fn(*mut c_void, *mut DxgiAdapterDesc1) -> i32,
    }

    type CreateDxgiFactory1Fn = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> i32;

    struct ModuleGuard(HMODULE);
    impl Drop for ModuleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
            }
        }
    }

    // IID_IDXGIFactory1 = {770aae78-f26f-4dba-a829-253c83d1b387}
    const IID_IDXGI_FACTORY1: Guid = Guid {
        data1: 0x770a_ae78,
        data2: 0xf26f,
        data3: 0x4dba,
        data4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };
    const DXGI_ERROR_NOT_FOUND: i32 = 0x887A_0002u32 as i32;

    let dll_w: [u16; 9] = [
        b'd' as u16,
        b'x' as u16,
        b'g' as u16,
        b'i' as u16,
        b'.' as u16,
        b'd' as u16,
        b'l' as u16,
        b'l' as u16,
        0,
    ];
    let module = unsafe { LoadLibraryW(dll_w.as_ptr()) };
    if module.is_null() {
        return Vec::new();
    }
    let _guard = ModuleGuard(module);

    let proc = unsafe { GetProcAddress(module, b"CreateDXGIFactory1\0".as_ptr()) };
    let Some(proc_fn) = proc else {
        return Vec::new();
    };
    let create_factory: CreateDxgiFactory1Fn = unsafe { core::mem::transmute(proc_fn) };

    let mut factory: *mut c_void = core::ptr::null_mut();
    let hr = unsafe { create_factory(&IID_IDXGI_FACTORY1, &mut factory) };
    if hr < 0 || factory.is_null() {
        return Vec::new();
    }

    let mut raw_adapters = Vec::new();
    unsafe {
        let factory_vtbl = *(factory as *const *const IdxgiFactory1Vtbl);
        for index in 0..64u32 {
            let mut adapter: *mut c_void = core::ptr::null_mut();
            let ehr = ((*factory_vtbl).enum_adapters1)(factory, index, &mut adapter);
            if ehr == DXGI_ERROR_NOT_FOUND || ehr < 0 || adapter.is_null() {
                break;
            }
            let adapter_vtbl = *(adapter as *const *const IdxgiAdapter1Vtbl);
            let mut desc = core::mem::MaybeUninit::<DxgiAdapterDesc1>::zeroed();
            let dhr = ((*adapter_vtbl).get_desc1)(adapter, desc.as_mut_ptr());
            if dhr >= 0 {
                let desc = desc.assume_init();
                let nul_pos = desc
                    .description
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(desc.description.len());
                let name = String::from_utf16_lossy(&desc.description[..nul_pos])
                    .trim()
                    .to_string();
                raw_adapters.push(classify_gpu_adapter(
                    index as i32,
                    name,
                    desc.vendor_id,
                    desc.dedicated_video_memory as u64,
                    desc.flags,
                ));
            }
            ((*adapter_vtbl).release)(adapter);
        }
        ((*factory_vtbl).release)(factory);
    }

    raw_adapters
}

#[cfg(not(windows))]
fn enumerate_raw_gpu_adapters() -> Vec<GpuAdapterInfo> {
    Vec::new()
}

/// Enumerate DirectML-compatible hardware GPU adapters using Windows DXGI.
pub fn enumerate_gpu_adapters() -> Vec<GpuAdapterInfo> {
    filter_gpu_adapters(enumerate_raw_gpu_adapters())
}

// ---------------------------------------------------------------------------
// Exact Pillow BILINEAR GRAY8 resampling & Segmentation preprocessing/geometry
// ---------------------------------------------------------------------------

struct ResampleKernel {
    bounds: Vec<(usize, usize)>,
    coeffs: Vec<i32>,
    ksize: usize,
}

fn precompute_pillow_bilinear_coeffs(in_size: usize, out_size: usize) -> ResampleKernel {
    let scale = (in_size as f64) / (out_size as f64);
    let filterscale = scale.max(1.0);
    let support = 1.0 * filterscale;
    let ksize = (support.ceil() as usize) * 2 + 1;
    let inv_scale = 1.0 / filterscale;
    let shift_scale = (1u64 << PRECISION_BITS) as f64;

    let mut bounds = Vec::with_capacity(out_size);
    let mut coeffs = vec![0i32; out_size * ksize];
    let mut temp_w = vec![0.0f64; ksize];

    for xx in 0..out_size {
        let center = (xx as f64 + 0.5) * scale;
        let xmin = ((center - support + 0.5).floor() as isize).max(0) as usize;
        let xmax = ((center + support + 0.5).floor() as isize).min(in_size as isize) as usize;
        let xsize = xmax.saturating_sub(xmin);
        let mut ww = 0.0f64;
        for x in 0..xsize {
            let v = ((x + xmin) as f64 - center + 0.5) * inv_scale;
            let av = v.abs();
            let w = if av < 1.0 { 1.0 - av } else { 0.0 };
            temp_w[x] = w;
            ww += w;
        }
        let dst = &mut coeffs[xx * ksize..xx * ksize + xsize];
        for x in 0..xsize {
            let norm = if ww != 0.0 { temp_w[x] / ww } else { 0.0 };
            dst[x] = if norm < 0.0 {
                (-0.5 + norm * shift_scale) as i32
            } else {
                (0.5 + norm * shift_scale) as i32
            };
        }
        bounds.push((xmin, xsize));
    }

    ResampleKernel {
        bounds,
        coeffs,
        ksize,
    }
}

/// Exact Pillow `Image.Resampling.BILINEAR` GRAY8 resize (separable horizontal then vertical,
/// 22-bit fixed-point quantized triangle filter matching `ImagingResample.c`).
pub fn resize_pillow_bilinear_gray8(
    gray: &[u8],
    in_w: usize,
    in_h: usize,
    out_w: usize,
    out_h: usize,
) -> Result<Vec<u8>, String> {
    if in_w == 0 || in_h == 0 || out_w == 0 || out_h == 0 {
        return Err("Resize dimensions must be positive".to_string());
    }
    if gray.len() != in_w * in_h {
        return Err(format!(
            "Expected {} grayscale bytes for {}x{}, got {}",
            in_w * in_h,
            in_w,
            in_h,
            gray.len()
        ));
    }
    if in_w == out_w && in_h == out_h {
        return Ok(gray.to_vec());
    }

    let half: i64 = 1i64 << (PRECISION_BITS - 1);

    // Horizontal pass: in_h x in_w -> in_h x out_w
    let horiz: Vec<u8> = if out_w != in_w {
        let kernel = precompute_pillow_bilinear_coeffs(in_w, out_w);
        let mut tmp = vec![0u8; in_h * out_w];
        for y in 0..in_h {
            let src_row = &gray[y * in_w..(y + 1) * in_w];
            let dst_row = &mut tmp[y * out_w..(y + 1) * out_w];
            for xx in 0..out_w {
                let (xmin, xsize) = kernel.bounds[xx];
                let k = &kernel.coeffs[xx * kernel.ksize..xx * kernel.ksize + xsize];
                let mut acc = half;
                for x in 0..xsize {
                    acc += (src_row[xmin + x] as i64) * (k[x] as i64);
                }
                let v = (acc >> PRECISION_BITS).clamp(0, 255) as u8;
                dst_row[xx] = v;
            }
        }
        tmp
    } else {
        gray.to_vec()
    };

    if out_h == in_h {
        return Ok(horiz);
    }

    // Vertical pass: in_h x out_w -> out_h x out_w
    let kernel = precompute_pillow_bilinear_coeffs(in_h, out_h);
    let mut out = vec![0u8; out_h * out_w];
    for yy in 0..out_h {
        let (ymin, ysize) = kernel.bounds[yy];
        let k = &kernel.coeffs[yy * kernel.ksize..yy * kernel.ksize + ysize];
        let dst_row = &mut out[yy * out_w..(yy + 1) * out_w];
        for x in 0..out_w {
            let mut acc = half;
            for y in 0..ysize {
                acc += (horiz[(ymin + y) * out_w + x] as i64) * (k[y] as i64);
            }
            dst_row[x] = (acc >> PRECISION_BITS).clamp(0, 255) as u8;
        }
    }
    Ok(out)
}

/// Exact Pillow `BILINEAR` GRAY8 resize from 400x400 followed by `/ 255.0` to `f32`.
/// Fill a pre-allocated float buffer with normalized `[0, 1]` grayscale input (`height * width`),
/// avoiding per-frame heap allocation when `out` already has capacity.
pub fn prepare_input_into(
    gray400: &[u8],
    width: usize,
    height: usize,
    out: &mut Vec<f32>,
) -> Result<(), String> {
    if gray400.len() != 400 * 400 {
        return Err("image must be a 400x400 uint8 grayscale array".to_string());
    }
    if !(1..=400).contains(&width) || !(1..=400).contains(&height) {
        return Err("Input dimensions must be between 1 and 400".to_string());
    }
    let expected = width * height;
    if out.len() != expected {
        out.resize(expected, 0.0);
    }
    if width == 400 && height == 400 {
        for (dst, &px) in out.iter_mut().zip(gray400.iter()) {
            *dst = (px as f32) / 255.0;
        }
    } else {
        let resized = resize_pillow_bilinear_gray8(gray400, 400, 400, width, height)?;
        for (dst, &px) in out.iter_mut().zip(resized.iter()) {
            *dst = (px as f32) / 255.0;
        }
    }
    Ok(())
}

pub fn prepare_input(gray400: &[u8], width: usize, height: usize) -> Result<Vec<f32>, String> {
    let mut out = Vec::new();
    prepare_input_into(gray400, width, height, &mut out)?;
    Ok(out)
}

/// Exact 2x2 average downsample of a 400x400 grayscale image to 200x200 with `(+ 2) >> 2`.
pub fn downsample400(gray400: &[u8]) -> Result<Vec<u8>, String> {
    if gray400.len() != 400 * 400 {
        return Err("image must be a 400x400 uint8 grayscale array".to_string());
    }
    let mut out = vec![0u8; 200 * 200];
    for y in 0..200 {
        let r0 = (y * 2) * 400;
        let r1 = (y * 2 + 1) * 400;
        let dst_row = y * 200;
        for x in 0..200 {
            let x2 = x * 2;
            let sum = gray400[r0 + x2] as u16
                + gray400[r1 + x2] as u16
                + gray400[r0 + x2 + 1] as u16
                + gray400[r1 + x2 + 1] as u16
                + 2;
            out[dst_row + x] = (sum >> 2) as u8;
        }
    }
    Ok(out)
}

/// Bilinear resize `200x200 -> 224x224` with `align_corners = false` matching PyTorch `to_input`.
pub fn to_segmentation_input(frame200: &[u8]) -> Result<Vec<f32>, String> {
    if frame200.len() != 200 * 200 {
        return Err("frame200 must be a 200x200 uint8 grayscale array".to_string());
    }
    let mut f200 = vec![0.0f32; 200 * 200];
    for (dst, &src) in f200.iter_mut().zip(frame200.iter()) {
        *dst = (src as f32) / 255.0;
    }

    let in_size = 200usize;
    let out_size = 224usize;
    let scale = (in_size as f32) / (out_size as f32);

    let mut coords = Vec::with_capacity(out_size);
    for i in 0..out_size {
        let src = ((i as f32 + 0.5) * scale - 0.5).clamp(0.0, (in_size - 1) as f32);
        let i0 = src.floor() as usize;
        let i1 = (i0 + 1).min(in_size - 1);
        let w = src - (i0 as f32);
        coords.push((i0, i1, w));
    }

    let mut out = vec![0.0f32; out_size * out_size];
    for (oy, &(y0, y1, wy)) in coords.iter().enumerate() {
        let row0 = &f200[y0 * in_size..(y0 + 1) * in_size];
        let row1 = &f200[y1 * in_size..(y1 + 1) * in_size];
        let dst = &mut out[oy * out_size..(oy + 1) * out_size];
        let one_my = 1.0 - wy;
        for (ox, &(x0, x1, wx)) in coords.iter().enumerate() {
            let one_mx = 1.0 - wx;
            let top = row0[x0] * one_mx + row0[x1] * wx;
            let bot = row1[x0] * one_mx + row1[x1] * wx;
            dst[ox] = top * one_my + bot * wy;
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeometryResult {
    pub present: bool,
    pub mask_area: i64,
    pub centroid: Option<[f64; 2]>,
    pub nose: Option<[f64; 2]>,
    pub nose_area: i64,
    pub left: f64,
    pub right: f64,
    pub out: f64,
    pub angle: Option<f64>,
    pub position: f64,
    #[serde(skip_serializing)]
    pub mask: Vec<bool>,
    pub raw: bool,
    pub raw_angle: Option<f64>,
}

/// Reference thresholds/weighted geometry matching `pc-studio/model.py::geometry`.
/// Overlay coordinates use the 400px image space.
pub fn geometry(frame200: &[u8], prob56: &[f32]) -> Result<GeometryResult, String> {
    if frame200.len() != 200 * 200 {
        return Err("frame200 must be 200x200".to_string());
    }
    if prob56.len() != 56 * 56 {
        return Err("prob56 must be 56x56".to_string());
    }

    let mut mask = vec![false; 56 * 56];
    let mut area: usize = 0;
    let mut w_sum = 0.0f64;
    let mut wx_sum = 0.0f64;
    let mut wy_sum = 0.0f64;
    let scale = 200.0f64 / 56.0f64;

    for y in 0..56 {
        for x in 0..56 {
            let idx = y * 56 + x;
            let p = prob56[idx];
            if p > 0.5 {
                mask[idx] = true;
                area += 1;
                let w = p as f64;
                w_sum += w;
                wx_sum += (x as f64 + 0.5) * scale * w;
                wy_sum += (y as f64 + 0.5) * scale * w;
            }
        }
    }

    let mut nose_area: usize = 0;
    let mut nx_sum = 0.0f64;
    let mut ny_sum = 0.0f64;
    for y in 0..200 {
        let row = y * 200;
        for x in 0..200 {
            if (frame200[row + x] as f32) / 255.0 >= 0.94f32 {
                nose_area += 1;
                nx_sum += x as f64;
                ny_sum += y as f64;
            }
        }
    }

    let (nose, nx_mean, ny_mean) = if nose_area > 0 {
        let xm = nx_sum / (nose_area as f64);
        let ym = ny_sum / (nose_area as f64);
        (Some([xm * 2.0, ym * 2.0]), xm, ym)
    } else {
        (None, 0.0, 0.0)
    };

    let (centroid, tx, ty) = if area > 0 {
        let tx = wx_sum / w_sum;
        let ty = wy_sum / w_sum;
        (Some([tx * 2.0, ty * 2.0]), tx, ty)
    } else {
        (None, 0.0, 0.0)
    };

    let mut raw_angle = None;
    if area >= 20 && nose_area >= 50 {
        let candidate = (ty - ny_mean).atan2(tx - nx_mean);
        if candidate > 0.0 && candidate < 1.7 {
            raw_angle = Some(candidate);
        }
    }

    let mut present = area >= 100 && nose_area >= 50;
    let mut angle = None;
    let mut position = 0.0f64;
    if present {
        let candidate = (ty - ny_mean).atan2(tx - nx_mean);
        if candidate > 0.0 && candidate < 1.7 {
            angle = Some(candidate);
            let (left, center, right) = SEGMENTATION_CALIBRATION;
            let denom = if candidate < center {
                center - left
            } else {
                right - center
            };
            let p = ((candidate - center) / denom).clamp(-1.0, 1.0);
            position = if p.abs() < 0.06 {
                0.0
            } else {
                (p.abs() - 0.06) / 0.94 * if p > 0.0 { 1.0 } else { -1.0 }
            };
        } else {
            present = false;
        }
    }

    Ok(GeometryResult {
        present,
        mask_area: area as i64,
        centroid,
        nose,
        nose_area: nose_area as i64,
        left: if position < 0.0 { -position } else { 0.0 },
        right: if position > 0.0 { position } else { 0.0 },
        out: if present { 1.0 } else { 0.0 },
        angle,
        position,
        mask,
        raw: raw_angle.is_some(),
        raw_angle,
    })
}

// ---------------------------------------------------------------------------
// Predictions & unified MouthModel / LoadedModel API
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct TimingMs {
    pub preprocess: f64,
    pub inference: f64,
    pub postprocess: f64,
    pub total: f64,
}

fn serialize_f32_50<S>(values: &[f32; 50], serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    values.as_slice().serialize(serializer)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FacePrediction {
    pub redon_trigger: bool,
    #[serde(serialize_with = "serialize_f32_50")]
    pub values: [f32; 50],
    pub channels: BTreeMap<String, f32>,
    pub valid_mask: u64,
    pub schema: &'static str,
    pub timing_ms: TimingMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MouthLinkPrediction {
    pub out: f64,
    pub left: f64,
    pub right: f64,
    pub up: f64,
    pub down: f64,
    pub roll: f64,
    pub present: bool,
    pub extended: bool,
    pub out_hysteresis: [f64; 2],
    pub timing_ms: TimingMs,
}

impl MouthLinkPrediction {
    pub fn to_raw_tongue_input(&self) -> RawTongueInput {
        RawTongueInput {
            state: None,
            present: self.present,
            left: self.left,
            right: self.right,
            out: self.out,
            extended: self.extended,
            up: Some(self.up),
            down: Some(self.down),
            roll: Some(self.roll),
            out_hysteresis: Some(self.out_hysteresis),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentationPrediction {
    #[serde(flatten)]
    pub geometry: GeometryResult,
    pub engine: String,
    pub device: String,
    pub timing_ms: TimingMs,
}

impl SegmentationPrediction {
    pub fn to_raw_tongue_input(&self) -> RawTongueInput {
        RawTongueInput {
            state: None,
            present: self.geometry.present,
            left: self.geometry.left,
            right: self.geometry.right,
            out: self.geometry.out,
            extended: false,
            up: None,
            down: None,
            roll: None,
            out_hysteresis: None,
        }
    }

    pub fn to_wizard_raw(&self) -> WizardFrameRaw {
        WizardFrameRaw {
            nose_area: self.geometry.nose_area,
            raw_angle: self.geometry.raw_angle,
            mask_area: self.geometry.mask_area,
            mask: self.geometry.mask.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum ModelOutput {
    Face50(FacePrediction),
    MouthLink(MouthLinkPrediction),
    Segmentation(SegmentationPrediction),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PredictContext {
    pub stale_ms: f64,
    pub session_id: Option<u64>,
    pub source_ns: Option<u64>,
}

impl Default for PredictContext {
    fn default() -> Self {
        Self {
            stale_ms: 120.0,
            session_id: None,
            source_ns: None,
        }
    }
}

/// Trait implemented by all real models and mock test models for `Runtime`.
pub trait MouthModel: Send {
    fn head_command(&mut self, _action: &str, _step: usize) -> Result<usize, String> {
        Err("Start a FONC-enabled whole-mouth model first".into())
    }
    fn head_command_v2(&mut self, _action: &str, _target: Option<&str>) -> Result<Value, String> {
        Err("Start a FONC-enabled whole-mouth model first".into())
    }
    fn is_personal_collecting(&self) -> bool {
        false
    }
    fn model_kind(&self) -> &'static str;
    fn describe(&self) -> Value;
    fn predict(&mut self, gray400: &[u8], ctx: PredictContext) -> Result<ModelOutput, String>;
    fn reset_state(&mut self);
    fn is_temporal(&self) -> bool;
}

// ---------------------------------------------------------------------------
// Internal ORT backend session + provider selection
// ---------------------------------------------------------------------------

struct OrtSessionMeta {
    checkpoint: String,
    artifact: String,
    requested_device: String,
    engine: String,
    device: String,
    provider: String,
    providers: Vec<String>,
    available_providers: Vec<String>,
    fallbacks: Vec<Value>,
    gpu_device_id: i32,
    intra_threads: usize,
    load_ms: f64,
    session: Session,
}

const AUTO_PROVIDER_ORDER: [(&str, &str); 4] = [
    ("onnx", "dml"),
    ("onnx", "cuda"),
    ("onnx", "openvino"),
    ("onnx", "cpu"),
];

fn parse_device_spec(device: &str) -> Result<(String, String), String> {
    if device == "onnxgraph" {
        return Ok(("onnx".to_string(), "cuda".to_string()));
    }
    let (engine, dev) = if let Some((prefix, rest)) = device.split_once(':') {
        if matches!(prefix, "torch" | "torchscript" | "onnx" | "onnxgraph") {
            (prefix.to_string(), rest.to_string())
        } else {
            ("onnx".to_string(), device.to_string())
        }
    } else {
        ("onnx".to_string(), device.to_string())
    };

    if matches!(engine.as_str(), "torch" | "torchscript") {
        return Err("ONNX Runtime backend required; torch/torchscript is not supported".to_string());
    }
    if dev != "auto" && provider_name(&dev).is_none() {
        return Err("device must be auto, cuda, dml, openvino, cpu, or engine:device".to_string());
    }
    if engine == "onnxgraph" {
        if dev != "cuda" {
            return Err("onnxgraph requires CUDA".to_string());
        }
        return Ok(("onnx".to_string(), "cuda".to_string()));
    }
    Ok((engine, dev))
}

fn plan_provider_choices(
    requested_device: &str,
    available_providers: &[String],
) -> Result<(Vec<(String, String)>, bool), String> {
    let (engine, dev) = parse_device_spec(requested_device)?;
    let is_auto = dev == "auto";
    let choices: Vec<(String, String)> = if is_auto {
        AUTO_PROVIDER_ORDER
            .into_iter()
            .filter(|&(_, target)| {
                provider_name(target)
                    .is_some_and(|p| available_providers.iter().any(|ap| ap == p))
            })
            .map(|(eng, target)| (eng.to_string(), target.to_string()))
            .collect()
    } else {
        vec![(engine, dev)]
    };
    if choices.is_empty() {
        return Err("No supported ONNX Runtime execution provider is available".to_string());
    }
    Ok((choices, is_auto))
}

fn strip_win_verbatim_prefix_str(s: &str) -> String {
    #[cfg(windows)]
    {
        if let Some(after_prefix) = s.strip_prefix(r"\\?\") {
            if let Some(unc_rest) = after_prefix
                .strip_prefix(r"UNC\")
                .or_else(|| after_prefix.strip_prefix(r"unc\"))
            {
                return format!(r"\\{unc_rest}");
            }
            return after_prefix.to_string();
        }
    }
    s.to_string()
}

fn canonical_path_string(path: &Path) -> String {
    match fs::canonicalize(path) {
        Ok(canon) => strip_win_verbatim_prefix_str(&canon.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

#[derive(Debug, Clone)]
struct IoSpec {
    fonc_dim: Option<usize>,
    input_name: String,
    input_shape: [usize; 4],
    state_input_name: Option<String>,
    state_output_name: Option<String>,
    state_shape: Option<[usize; 2]>,
    allow_auto_detect_state: bool,
}

fn auto_detect_state(session: &Session, spec: &mut IoSpec) {
    if !spec.allow_auto_detect_state || spec.state_input_name.is_some() {
        return;
    }
    let inputs = session.inputs();
    let outputs = session.outputs();
    if inputs.len() == 2 && outputs.len() == 2 {
        let s_in = &inputs[1];
        let s_out = &outputs[1];
        if s_in.name() == "h_in" && s_out.name() == "h_out" {
            if let (
                ValueType::Tensor {
                    ty: TensorElementType::Float32,
                    shape: in_shape,
                    ..
                },
                ValueType::Tensor {
                    ty: TensorElementType::Float32,
                    shape: out_shape,
                    ..
                },
            ) = (s_in.dtype(), s_out.dtype())
            {
                if in_shape.len() == 2
                    && in_shape[0] == 1
                    && in_shape[1] > 0
                    && in_shape == out_shape
                {
                    spec.state_input_name = Some("h_in".to_string());
                    spec.state_output_name = Some("h_out".to_string());
                    spec.state_shape = Some([1, in_shape[1] as usize]);
                }
            }
        }
    }
}

fn build_session_for_provider(
    env: &Environment,
    artifact: &Path,
    target_device: &str,
    available_providers: &[String],
    spec: &mut IoSpec,
    options: &SessionLoadOptions,
    dml_device_id: i32,
) -> Result<(Session, String, Vec<String>, usize), String> {
    let provider = provider_name(target_device)
        .ok_or_else(|| format!("Unsupported target device: {target_device}"))?;
    if !available_providers.iter().any(|p| p == provider) {
        return Err(format!("{provider} is not installed in this runtime"));
    }

    let logical_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    let intra_threads = resolve_intra_threads(target_device, options.cpu_threads, logical_cpus);

    let mut builder = Session::builder(env)
        .map_err(|e| e.to_string())?
        .with_intra_threads(intra_threads)
        .map_err(|e| e.to_string())?
        .with_inter_threads(1)
        .map_err(|e| e.to_string())?
        .with_intra_op_spinning(false)
        .map_err(|e| e.to_string())?
        .with_inter_op_spinning(false)
        .map_err(|e| e.to_string())?;

    let mut ep_list: Vec<ExecutionProviderDispatch> = Vec::new();
    let mut active_providers = Vec::new();

    match target_device {
        "cuda" => {
            let cuda = ep::CUDA::default()
                .with_conv_algorithm_search(ep::cuda::ConvAlgorithmSearch::Heuristic)
                .with_tf32(false);
            ep_list.push(cuda.build().error_on_failure());
            ep_list.push(ep::CPU::default().with_arena_allocator(true).build());
            active_providers.push(provider.to_string());
            active_providers.push("CPUExecutionProvider".to_string());
        }
        "dml" => {
            builder = builder
                .with_memory_pattern(false)
                .map_err(|e| e.to_string())?
                .with_parallel_execution(false)
                .map_err(|e| e.to_string())?;
            ep_list.push(
                ep::DirectML::default()
                    .with_device_id(dml_device_id)
                    .build()
                    .error_on_failure(),
            );
            ep_list.push(ep::CPU::default().with_arena_allocator(true).build());
            active_providers.push(provider.to_string());
            active_providers.push("CPUExecutionProvider".to_string());
        }
        "openvino" => {
            builder = builder
                .with_optimization_level(GraphOptimizationLevel::Disable)
                .map_err(|e| e.to_string())?;
            let ov = ep::OpenVINO::default()
                .with_device_type("GPU")
                .with_arbitrary_config(
                    "load_config",
                    r#"{"GPU":{"INFERENCE_PRECISION_HINT":"f32","PERFORMANCE_HINT":"LATENCY"}}"#,
                );
            ep_list.push(ov.build().error_on_failure());
            ep_list.push(ep::CPU::default().with_arena_allocator(true).build());
            active_providers.push(provider.to_string());
            active_providers.push("CPUExecutionProvider".to_string());
        }
        "cpu" => {
            ep_list.push(ep::CPU::default().with_arena_allocator(true).build().error_on_failure());
            active_providers.push("CPUExecutionProvider".to_string());
        }
        _ => unreachable!(),
    }

    let mut session = builder
        .with_execution_providers(ep_list)
        .map_err(|e| format!("{provider} did not initialize: {e}"))?
        .commit_from_file(artifact)
        .map_err(|e| format!("Failed to create ORT session for {provider}: {e}"))?;

    auto_detect_state(&session, spec);

    // Warmup & verify execution before accepting this provider.
    let input_elems: usize = spec.input_shape.iter().product();
    let sample = vec![0.0f32; input_elems];
    let state_sample = spec.state_shape.map(|[r, c]| vec![0.0f32; r * c]);

    let input_ref = TensorRef::from_array_view((spec.input_shape, sample.as_slice()))
        .map_err(|e| e.to_string())?;
    if let (Some(s_in), Some(s_shape), Some(s_buf)) = (
        &spec.state_input_name,
        spec.state_shape,
        state_sample.as_deref(),
    ) {
        let state_ref =
            TensorRef::from_array_view((s_shape, s_buf)).map_err(|e| e.to_string())?;
        let _ = session
            .run(ort::inputs![
                spec.input_name.as_str() => input_ref,
                s_in.as_str() => state_ref,
            ])
            .map_err(|e| format!("Warmup inference failed on {provider}: {e}"))?;
    } else if let Some(dim) = spec.fonc_dim {
        let zeros = vec![0f32; dim];
        let delta =
            TensorRef::from_array_view(([1, dim], zeros.as_slice())).map_err(|e| e.to_string())?;
        session
            .run(ort::inputs!["frame"=> input_ref,"fonc_delta"=> delta])
            .map_err(|e| format!("FONC warmup on {provider}: {e}"))?;
    } else {
        let _ = session
            .run(ort::inputs![spec.input_name.as_str() => input_ref])
            .map_err(|e| format!("Warmup inference failed on {provider}: {e}"))?;
    }

    Ok((session, provider.to_string(), active_providers, intra_threads))
}

fn load_ort_session(
    checkpoint: &Path,
    artifact: &Path,
    requested_device: &str,
    spec: &mut IoSpec,
    options: &SessionLoadOptions,
) -> Result<OrtSessionMeta, String> {
    let start = Instant::now();
    let _ = parse_device_spec(requested_device)?;
    if !artifact.is_file() {
        return Err(format!("ONNX model does not exist: {}", artifact.display()));
    }

    let env = ensure_ort_environment()?;
    let available_providers = available_ort_providers()?;
    let (choices, is_auto) = plan_provider_choices(requested_device, &available_providers)?;
    let raw_adapters = if choices.iter().any(|(_, t)| t == "dml") {
        enumerate_raw_gpu_adapters()
    } else {
        Vec::new()
    };

    let mut fallbacks = Vec::new();
    for (eng, target) in choices {
        let dml_candidates: Vec<i32> = if target == "dml" {
            let hw: Vec<i32> = raw_adapters
                .iter()
                .filter(|a| !a.is_software)
                .map(|a| a.id)
                .collect();
            if options.gpu_device_id >= 0 {
                if let Some(a) = raw_adapters.iter().find(|a| a.id == options.gpu_device_id) {
                    if a.is_software {
                        let err = format!(
                            "DirectML GPU adapter #{} ({}) is a software/virtual renderer",
                            a.id, a.name
                        );
                        if !is_auto {
                            return Err(err);
                        }
                        fallbacks.push(json!({
                            "engine": eng,
                            "device": target,
                            "error": err,
                        }));
                        hw
                    } else if is_auto {
                        let mut list = vec![options.gpu_device_id];
                        for id in hw {
                            if id != options.gpu_device_id {
                                list.push(id);
                            }
                        }
                        list
                    } else {
                        vec![options.gpu_device_id]
                    }
                } else if is_auto {
                    let mut list = vec![options.gpu_device_id];
                    for id in hw {
                        if id != options.gpu_device_id {
                            list.push(id);
                        }
                    }
                    list
                } else {
                    vec![options.gpu_device_id]
                }
            } else if hw.is_empty() {
                if !raw_adapters.is_empty() {
                    let err = "No hardware DirectML GPU adapter found (software/WARP adapters skipped)".to_string();
                    if !is_auto {
                        return Err(err);
                    }
                    fallbacks.push(json!({
                        "engine": eng,
                        "device": target,
                        "error": err,
                    }));
                    continue;
                }
                vec![resolve_dml_device_id(options.gpu_device_id, &raw_adapters)]
            } else {
                hw
            }
        } else {
            vec![0]
        };

        for dml_device_id in dml_candidates {
            let mut trial_spec = spec.clone();
            match build_session_for_provider(
                &env,
                artifact,
                &target,
                &available_providers,
                &mut trial_spec,
                options,
                dml_device_id,
            ) {
                Ok((session, provider, providers, intra_threads)) => {
                    *spec = trial_spec;
                    return Ok(OrtSessionMeta {
                        checkpoint: canonical_path_string(checkpoint),
                        artifact: canonical_path_string(artifact),
                        requested_device: requested_device.to_string(),
                        engine: eng,
                        device: target.clone(),
                        provider,
                        providers,
                        available_providers,
                        fallbacks,
                        gpu_device_id: if target == "dml" { dml_device_id } else { 0 },
                        intra_threads,
                        load_ms: start.elapsed().as_secs_f64() * 1000.0,
                        session,
                    });
                }
                Err(err) => {
                    if !is_auto && options.gpu_device_id >= 0 {
                        return Err(err);
                    }
                    fallbacks.push(json!({
                        "engine": eng,
                        "device": if target == "dml" { format!("dml:{dml_device_id}") } else { target.clone() },
                        "error": err,
                    }));
                }
            }
        }
        if !is_auto {
            let last_err = fallbacks
                .last()
                .and_then(|v| v["error"].as_str())
                .unwrap_or("DirectML initialization failed");
            return Err(last_err.to_string());
        }
    }

    Err(format!(
        "All ONNX Runtime backends failed: {}",
        serde_json::to_string(&fallbacks).unwrap_or_default()
    ))
}

fn lookup_output<'a, V>(
    getter: impl FnOnce(&str) -> Option<&'a V>,
    name: &str,
) -> Result<&'a V, String> {
    if name.is_empty() {
        return Err("ONNX session output name cannot be empty".to_string());
    }
    getter(name).ok_or_else(|| format!("ONNX session output '{name}' is missing"))
}

fn extract_output_f32<'a>(
    outputs: &'a SessionOutputs<'_>,
    name: &str,
) -> Result<(&'a [i64], &'a [f32]), String> {
    let value = lookup_output(|k| outputs.get(k), name)?;
    let (shape, data) = value
        .try_extract_tensor::<f32>()
        .map_err(|e| e.to_string())?;
    Ok((shape.as_ref(), data))
}

fn check_outlet_f32_tail(outlet: &ort::value::Outlet, expected_name: &str, tail: &[i64]) -> bool {
    if outlet.name() != expected_name {
        return false;
    }
    match outlet.dtype() {
        ValueType::Tensor {
            ty: TensorElementType::Float32,
            shape,
            ..
        } => shape.len() == tail.len() + 1 && shape[1..] == *tail,
        _ => false,
    }
}

fn check_outlet_f32_exact(outlet: &ort::value::Outlet, expected_name: &str, expected: &[i64]) -> bool {
    if outlet.name() != expected_name {
        return false;
    }
    match outlet.dtype() {
        ValueType::Tensor {
            ty: TensorElementType::Float32,
            shape,
            ..
        } => shape.as_ref() == expected,
        _ => false,
    }
}

fn parse_strict_usize_dim(val: Option<&Value>, err_msg: &str) -> Result<usize, String> {
    let Some(v) = val else {
        return Err(err_msg.to_string());
    };
    if v.is_boolean() {
        return Err(err_msg.to_string());
    }
    let Some(n) = v.as_i64() else {
        return Err(err_msg.to_string());
    };
    if !(1..=400).contains(&n) {
        return Err(err_msg.to_string());
    }
    Ok(n as usize)
}

fn parse_string_list(val: &Value) -> Option<Vec<String>> {
    let arr = val.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(item.as_str()?.to_string());
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// FaceModel (pico-mouth50-v1, stateless or stateful GRU)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct FaceManifest {
    channels: Vec<String>,
    channel_to_schema_idx: Vec<usize>,
    trained_channels: Vec<String>,
    validated_channels: Vec<String>,
    output_channels: Vec<String>,
    valid_mask: u64,
    width: usize,
    height: usize,
    temporal_kind: String,
    state_input_name: Option<String>,
    state_output_name: Option<String>,
    state_shape: Option<[usize; 2]>,
}

fn parse_face_manifest(meta: &Value) -> Result<FaceManifest, String> {
    let Some(obj) = meta.as_object() else {
        return Err("Whole-mouth model manifest must be a JSON object".to_string());
    };
    if obj.get("schema").and_then(|v| v.as_str()) != Some(SCHEMA) {
        return Err(format!("Whole-mouth model manifest schema must be {SCHEMA}"));
    }

    let channels = obj
        .get("channels")
        .and_then(parse_string_list)
        .ok_or_else(|| "Whole-mouth manifest requires all 50 unique named channels".to_string())?;
    let known_set: HashSet<&str> = FACE_CHANNELS.iter().copied().collect();
    let ch_set: HashSet<&str> = channels.iter().map(|s| s.as_str()).collect();
    if channels.len() != 50 || ch_set.len() != 50 || ch_set != known_set {
        return Err("Whole-mouth manifest requires all 50 unique named channels".to_string());
    }

    let trained_raw = obj
        .get("trained_channels")
        .and_then(parse_string_list)
        .ok_or_else(|| {
            "Whole-mouth manifest requires an explicit trained_channels list of known channels"
                .to_string()
        })?;
    let trained_set: HashSet<&str> = trained_raw.iter().map(|s| s.as_str()).collect();
    if trained_set.len() != trained_raw.len() || !trained_set.is_subset(&known_set) {
        return Err(
            "Whole-mouth manifest requires an explicit trained_channels list of known channels"
                .to_string(),
        );
    }
    let trained_channels: Vec<String> = FACE_CHANNELS
        .iter()
        .filter(|&&name| trained_set.contains(name))
        .map(|&s| s.to_string())
        .collect();

    let validated_raw = match obj.get("validated_channels") {
        None => Vec::new(),
        Some(v) => parse_string_list(v).ok_or_else(|| {
            "validated_channels must be a unique subset of trained_channels".to_string()
        })?,
    };
    let validated_set: HashSet<&str> = validated_raw.iter().map(|s| s.as_str()).collect();
    if validated_set.len() != validated_raw.len() || !validated_set.is_subset(&trained_set) {
        return Err("validated_channels must be a unique subset of trained_channels".to_string());
    }

    let mut validated_mask: u64 = 0;
    for name in &validated_raw {
        if let Some(idx) = channel_index(name) {
            validated_mask |= 1u64 << idx;
        }
    }

    let valid_mask: u64 = match obj.get("valid_mask") {
        None => 0,
        Some(v) => {
            if v.is_boolean() {
                return Err(
                    "valid_mask may enable only independently validated_channels".to_string(),
                );
            }
            let Some(u) = v.as_u64() else {
                return Err(
                    "valid_mask may enable only independently validated_channels".to_string(),
                );
            };
            if (u & !validated_mask) != 0 {
                return Err(
                    "valid_mask may enable only independently validated_channels".to_string(),
                );
            }
            u
        }
    };

    let validated_channels: Vec<String> = FACE_CHANNELS
        .iter()
        .filter(|&&name| validated_set.contains(name))
        .map(|&s| s.to_string())
        .collect();
    let output_channels: Vec<String> = FACE_CHANNELS
        .iter()
        .enumerate()
        .filter(|&(i, _)| (valid_mask & (1u64 << i)) != 0)
        .map(|(_, &s)| s.to_string())
        .collect();

    let width = parse_strict_usize_dim(
        obj.get("width"),
        "Whole-mouth input dimensions must be between 1 and 400",
    )?;
    let height = parse_strict_usize_dim(
        obj.get("height"),
        "Whole-mouth input dimensions must be between 1 and 400",
    )?;

    let (temporal_kind, state_input_name, state_output_name, state_shape) =
        parse_temporal_meta(obj)?;

    let channel_to_schema_idx: Vec<usize> = channels
        .iter()
        .map(|name| channel_index(name).expect("validated known channel"))
        .collect();

    Ok(FaceManifest {
        channels,
        channel_to_schema_idx,
        trained_channels,
        validated_channels,
        output_channels,
        valid_mask,
        width,
        height,
        temporal_kind,
        state_input_name,
        state_output_name,
        state_shape,
    })
}

fn parse_temporal_meta(
    obj: &Map<String, Value>,
) -> Result<(String, Option<String>, Option<String>, Option<[usize; 2]>), String> {
    let err = || {
        "Whole-mouth temporal manifest requires valid state_input, state_output, and state_shape [1, H]"
            .to_string()
    };

    let (kind, s_in, s_out, s_shape) = if let Some(temporal) =
        obj.get("temporal").and_then(|v| v.as_object())
    {
        let kind = temporal
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("gru_stateful")
            .to_string();
        let s_in = temporal
            .get("state_input")
            .map(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| Some("h_in".to_string()));
        let s_out = temporal
            .get("state_output")
            .map(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| Some("h_out".to_string()));
        let s_shape = temporal.get("state_shape");
        (kind, s_in, s_out, s_shape)
    } else if obj
        .get("state_input_name")
        .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.is_empty()))
        || obj
            .get("temporal_kind")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some("stateless"))
    {
        let kind = obj
            .get("temporal_kind")
            .and_then(|v| v.as_str())
            .unwrap_or("gru_stateful")
            .to_string();
        let s_in = obj
            .get("state_input_name")
            .map(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| Some("h_in".to_string()));
        let s_out = obj
            .get("state_output_name")
            .map(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| Some("h_out".to_string()));
        let s_shape = obj.get("state_shape");
        (kind, s_in, s_out, s_shape)
    } else {
        return Ok(("stateless".to_string(), None, None, None));
    };

    if kind == "stateless" {
        return Ok(("stateless".to_string(), None, None, None));
    }

    let s_in = s_in.filter(|s| !s.is_empty()).ok_or_else(err)?;
    let s_out = s_out.filter(|s| !s.is_empty()).ok_or_else(err)?;
    let shape_arr = s_shape.and_then(|v| v.as_array()).ok_or_else(err)?;
    if shape_arr.len() != 2 {
        return Err(err());
    }
    let d0 = shape_arr[0].as_i64().filter(|_| !shape_arr[0].is_boolean()).ok_or_else(err)?;
    let d1 = shape_arr[1].as_i64().filter(|_| !shape_arr[1].is_boolean()).ok_or_else(err)?;
    if d0 != 1 || d1 <= 0 {
        return Err(err());
    }
    Ok((kind, Some(s_in), Some(s_out), Some([1, d1 as usize])))
}

pub struct FaceModel {
    model_id: Option<String>,
    personal: Option<crate::feature_head::FeatureHead>,
    last_fonc_prediction: Option<FacePrediction>,
    fonc: Option<crate::fonc_online::OnlineFoncState>,
    meta: OrtSessionMeta,
    #[allow(dead_code)]
    channels: Vec<String>,
    channel_to_schema_idx: Vec<usize>,
    trained_channels: Vec<String>,
    validated_channels: Vec<String>,
    output_channels: Vec<String>,
    valid_mask: u64,
    width: usize,
    height: usize,
    input_shape: [usize; 4],
    /// Pre-allocated normalized input tensor buffer (`height * width` floats) reused across frames.
    input_buf: Vec<f32>,
    temporal_kind: String,
    state_input_name: Option<String>,
    state_output_name: Option<String>,
    state_shape: Option<[usize; 2]>,
    state: Option<Vec<f32>>,
    state_session_id: Option<u64>,
    state_source_ns: Option<u64>,
}

impl FaceModel {
    pub const INPUT_NAME: &'static str = "frame";
    pub const OUTPUT_NAME: &'static str = "blendshapes";

    pub fn load(checkpoint: impl AsRef<Path>, device: &str) -> Result<Self, String> {
        Self::load_with_options(checkpoint, device, SessionLoadOptions::default())
    }

    pub fn load_with_options(
        checkpoint: impl AsRef<Path>,
        device: &str,
        options: SessionLoadOptions,
    ) -> Result<Self, String> {
        let path = checkpoint.as_ref();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "onnx" {
            return Err(
                "Whole-mouth inference requires an ONNX model and adjacent JSON manifest"
                    .to_string(),
            );
        }
        let manifest_path = path.with_extension("json");
        let manifest_text = fs::read_to_string(&manifest_path).map_err(|e| {
            format!(
                "Failed to read whole-mouth manifest {}: {e}",
                manifest_path.display()
            )
        })?;
        let manifest_json: Value = serde_json::from_str(&manifest_text)
            .map_err(|e| format!("Invalid JSON in {}: {e}", manifest_path.display()))?;
        let manifest = parse_face_manifest(&manifest_json)?;

        if device.starts_with("torch:") || device.starts_with("torchscript:") {
            return Err("Whole-mouth models support ONNX Runtime backends only".to_string());
        }

        let input_shape = [1, 1, manifest.height, manifest.width];
        let mut io_spec = IoSpec {
            fonc_dim: None,
            input_name: Self::INPUT_NAME.to_string(),
            input_shape,
            state_input_name: manifest.state_input_name.clone(),
            state_output_name: manifest.state_output_name.clone(),
            state_shape: manifest.state_shape,
            allow_auto_detect_state: true,
        };

        let fonc = manifest_json
            .get("fonc")
            .map(|v| {
                let m = serde_json::from_value(v.clone())
                    .map_err(|e| format!("Invalid FONC manifest: {e}"))?;
                crate::fonc_online::OnlineFoncState::from_manifest(&m)
            })
            .transpose()?;
        if fonc.is_some()
            && (manifest.width != 400
                || manifest.height != 400
                || !manifest.channel_to_schema_idx.iter().copied().eq(0..50))
        {
            return Err("Invalid FONC channel or input layout".into());
        }
        io_spec.fonc_dim = fonc.as_ref().map(|f| f.dim);
        let ort_meta = load_ort_session(path, path, device, &mut io_spec, &options)?;

        let state_input_name = io_spec.state_input_name;
        let state_output_name = io_spec.state_output_name;
        let state_shape = io_spec.state_shape;
        let temporal_kind = if state_input_name.is_some() && manifest.temporal_kind == "stateless" {
            "gru_stateful".to_string()
        } else {
            manifest.temporal_kind
        };

        // Validate session I/O contract strictly against manifest
        let inputs = ort_meta.session.inputs();
        let outputs = ort_meta.session.outputs();
        let frame_ok = !inputs.is_empty()
            && check_outlet_f32_tail(
                &inputs[0],
                Self::INPUT_NAME,
                &[1, manifest.height as i64, manifest.width as i64],
            )
            && !outputs.is_empty()
            && check_outlet_f32_tail(&outputs[0], Self::OUTPUT_NAME, &[50]);

        let state_ok = if let (Some(ref s_in), Some(ref s_out), Some([r, c])) =
            (&state_input_name, &state_output_name, state_shape)
        {
            inputs.len() == 2
                && outputs.len() == 2
                && check_outlet_f32_exact(&inputs[1], s_in, &[r as i64, c as i64])
                && check_outlet_f32_exact(&outputs[1], s_out, &[r as i64, c as i64])
        } else {
            inputs.len() == 1
                && if let Some(f) = &fonc {
                    outputs.len() == 2
                        && check_outlet_f32_exact(&outputs[1], "pre_cosine", &[1, f.dim as i64])
                } else {
                    outputs.len() == 1
                }
        };

        if !(frame_ok && state_ok) {
            return Err(
                "Whole-mouth ONNX frame/blendshapes contract does not match its manifest"
                    .to_string(),
            );
        }

        let model_id = manifest_json["model_id"].as_str().map(String::from);
        let personal = if let Some(ref f) = fonc {
            let id = model_id.as_deref().ok_or("Missing FONC model_id")?;
            let data_dir = options
                .data_dir
                .unwrap_or_else(crate::config::resolve_data_dir);
            Some(crate::feature_head::FeatureHead::load_lenient(
                data_dir,
                id.into(),
                crate::default_model::file_hash(path)?,
                f.dim,
            )?)
        } else {
            None
        };
        let mut model = Self {
            model_id,
            personal,
            fonc,
            last_fonc_prediction: None,
            meta: ort_meta,
            channels: manifest.channels,
            channel_to_schema_idx: manifest.channel_to_schema_idx,
            trained_channels: manifest.trained_channels,
            validated_channels: manifest.validated_channels,
            output_channels: manifest.output_channels,
            valid_mask: manifest.valid_mask,
            width: manifest.width,
            height: manifest.height,
            input_shape,
            input_buf: vec![0.0f32; manifest.width * manifest.height],
            temporal_kind,
            state_input_name,
            state_output_name,
            state_shape,
            state: None,
            state_session_id: None,
            state_source_ns: None,
        };
        model.reset_state();
        let zeros = vec![0u8; 400 * 400];
        let _ = model.predict_face(&zeros, PredictContext::default())?;
        model.reset_state();
        Ok(model)
    }

    pub fn provider(&self) -> &str {
        &self.meta.provider
    }

    pub fn hidden_state(&self) -> Option<&[f32]> {
        self.state.as_deref()
    }

    pub fn is_temporal(&self) -> bool {
        self.state_input_name.is_some()
    }

    pub fn reset_state(&mut self) {
        self.last_fonc_prediction = None;
        if let Some(f) = &mut self.fonc {
            f.reset_all();
        }
        if let Some(p) = &mut self.personal {
            p.pause();
        }
        self.state = self.state_shape.map(|[r, c]| vec![0.0f32; r * c]);
        self.state_session_id = None;
        self.state_source_ns = None;
    }

    pub fn describe(&self) -> Value {
        let unsupported: Vec<&str> = FACE_CHANNELS
            .iter()
            .copied()
            .filter(|name| !self.output_channels.iter().any(|c| c == name))
            .collect();
        let mut info = json!({
            "engine": self.meta.engine,
            "device": self.meta.device,
            "checkpoint": self.meta.checkpoint,
            "artifact": self.meta.artifact,
            "requested_device": self.meta.requested_device,
            "provider": self.meta.provider,
            "providers": self.meta.providers,
            "available_providers": self.meta.available_providers,
            "fallbacks": self.meta.fallbacks,
            "model_kind": "face50",
            "model_id": self.model_id,
            "fonc_enabled": self.fonc.is_some(),
            "personal_head_active": self.personal.as_ref().is_some_and(|p| p.active()),
            "personal_head": self.personal.as_ref().map(|p| p.describe()).unwrap_or(Value::Null),
            "schema": SCHEMA,
            "channels": FACE_CHANNELS.as_slice(),
            "trained_channels": self.trained_channels,
            "validated_channels": self.validated_channels,
            "output_channels": self.output_channels,
            "valid_mask": self.valid_mask.to_string(),
            "unsupported_channels": unsupported,
            "image_shape": [400, 400],
            "input_shape": self.input_shape,
            "preprocessing": "Pillow BILINEAR GRAY8 /255; no crop or horizontal flip",
            "temporal_smoothing": self.is_temporal(),
            "temporal_kind": self.temporal_kind,
            "runtime_filter": "One-Euro; smoothing_ms=0 bypasses",
            "geometry": false,
            "gpu_device_id": self.meta.gpu_device_id,
            "cpu_threads": self.meta.intra_threads,
            "load_ms": self.meta.load_ms,
        });
        if let (true, Some(shape)) = (self.is_temporal(), self.state_shape) {
            info["state_shape"] = json!([shape[0], shape[1]]);
        }
        info
    }

    fn should_reset_temporal_state(
        has_state: bool,
        state_session_id: Option<u64>,
        state_source_ns: Option<u64>,
        ctx: PredictContext,
    ) -> bool {
        if !has_state {
            return true;
        }
        if let (Some(sid), Some(prev_sid)) = (ctx.session_id, state_session_id) {
            if sid != prev_sid {
                return true;
            }
        }
        if let (Some(src_ns), Some(prev_ns)) = (ctx.source_ns, state_source_ns) {
            let dt_ms = (src_ns as i128 - prev_ns as i128) as f64 / 1e6;
            if dt_ms <= 0.0 || dt_ms > ctx.stale_ms {
                return true;
            }
        }
        false
    }

    pub fn predict_face(
        &mut self,
        gray400: &[u8],
        ctx: PredictContext,
    ) -> Result<FacePrediction, String> {
        let start = Instant::now();
        if gray400.len() != 160000 {
            return Err("Expected 400x400 gray frame".into());
        }
        if self.fonc.is_none() {
            prepare_input_into(gray400, self.width, self.height, &mut self.input_buf)?;
        }
        let pre = Instant::now();

        let raw_output: Vec<f32>;

        let mut redon_trigger = false;
        if let Some(fonc) = &mut self.fonc {
            if self.state_session_id != ctx.session_id {
                fonc.reset_all();
                self.last_fonc_prediction = None;
                self.state_session_id = ctx.session_id;
            }
            if ctx.source_ns.is_some() && self.state_source_ns == ctx.source_ns {
                if let Some(mut previous) = self.last_fonc_prediction.clone() {
                    previous.redon_trigger = false;
                    return Ok(previous);
                }
            }
            self.state_source_ns = ctx.source_ns;
            let (raw_dt, dt) = fonc.step_timing(ctx.source_ns);
            let (blocks, glare) = crate::fonc_online::compute_b50_and_glare_400(gray400);
            let gate = fonc.gate.step(&blocks, raw_dt);
            redon_trigger = gate.redon_trigger;
            if redon_trigger {
                fonc.reset_reservoir(true);
                fonc.last_valid_out.fill(0.0);
            }
            raw_output = if gate.is_occluded {
                fonc.occluded_output(gate.occluded_s).to_vec()
            } else {
                if self.input_buf.len() != gray400.len() {
                    self.input_buf.resize(gray400.len(), 0.0);
                }
                for (dst, &p) in self.input_buf.iter_mut().zip(gray400.iter()) {
                    *dst = (p as f32) * (1.0 / 255.0);
                }
                let frame =
                    TensorRef::from_array_view((self.input_shape, self.input_buf.as_slice()))
                        .map_err(|e| e.to_string())?;
                let delta =
                    TensorRef::from_array_view(([1, fonc.dim], fonc.cached_fonc_delta.as_slice()))
                        .map_err(|e| e.to_string())?;
                let outputs = self
                    .meta
                    .session
                    .run(ort::inputs!["frame"=>frame,"fonc_delta"=>delta])
                    .map_err(|e| e.to_string())?;
                let (_, p) = extract_output_f32(&outputs, "blendshapes")?;
                let (_, h) = extract_output_f32(&outputs, "pre_cosine")?;
                if h.len() != fonc.dim || !p.iter().chain(h).all(|v| v.is_finite()) {
                    return Err("Invalid FONC output".into());
                }
                let input_probs = p.try_into().map_err(|_| "Invalid blendshape count")?;
                if let Some(personal) = &mut self.personal {
                    if personal.collecting() {
                        let corrected: Vec<_> = h
                            .iter()
                            .zip(&fonc.cached_fonc_delta)
                            .map(|(h, d)| h - d)
                            .collect();
                        personal.collect(&corrected, ctx.source_ns);
                    }
                }
                let probabilities = fonc.postprocess_valid_frame(
                    &blocks,
                    glare,
                    dt,
                    gate.frame_valid_conf,
                    input_probs,
                    h,
                    self.personal.as_ref(),
                );
                probabilities.to_vec()
            };
        } else if self.is_temporal() {
            if Self::should_reset_temporal_state(
                self.state.is_some(),
                self.state_session_id,
                self.state_source_ns,
                ctx,
            ) {
                self.reset_state();
            }

            let state_shape = self.state_shape.unwrap();
            let state_len = state_shape[0] * state_shape[1];
            let state_buf = self
                .state
                .clone()
                .unwrap_or_else(|| vec![0.0f32; state_len]);
            let s_in_name = self.state_input_name.as_deref().unwrap();
            let s_out_name = self.state_output_name.as_deref().unwrap();

            let (out_vec, next_state_vec) = {
                let x_ref =
                    TensorRef::from_array_view((self.input_shape, self.input_buf.as_slice()))
                        .map_err(|e| e.to_string())?;
                let s_ref = TensorRef::from_array_view((state_shape, state_buf.as_slice()))
                    .map_err(|e| e.to_string())?;
                let run_res: Result<(Vec<f32>, Vec<f32>), String> = (|| {
                    let outputs = self
                        .meta
                        .session
                        .run(ort::inputs![
                            Self::INPUT_NAME => x_ref,
                            s_in_name => s_ref,
                        ])
                        .map_err(|e| e.to_string())?;
                    let (out_shape, out_data) = extract_output_f32(&outputs, Self::OUTPUT_NAME)?;
                    if out_shape != [1i64, 50] {
                        return Err("Whole-mouth model returned invalid blendshapes".to_string());
                    }
                    let (st_shape, st_data) = extract_output_f32(&outputs, s_out_name)?;
                    if st_shape != [state_shape[0] as i64, state_shape[1] as i64] {
                        return Err(
                            "Whole-mouth model returned invalid temporal state".to_string()
                        );
                    }
                    Ok((out_data.to_vec(), st_data.to_vec()))
                })();
                match run_res {
                    Ok(pair) => pair,
                    Err(err) => {
                        self.reset_state();
                        return Err(err);
                    }
                }
            };

            if out_vec.len() != 50 || !out_vec.iter().all(|v| v.is_finite()) {
                self.reset_state();
                return Err("Whole-mouth model returned invalid blendshapes".to_string());
            }
            if next_state_vec.len() != state_len || !next_state_vec.iter().all(|v| v.is_finite()) {
                self.reset_state();
                return Err("Whole-mouth model returned invalid temporal state".to_string());
            }
            self.state = Some(next_state_vec);
            if let Some(sid) = ctx.session_id {
                self.state_session_id = Some(sid);
            }
            if let Some(ns) = ctx.source_ns {
                self.state_source_ns = Some(ns);
            }
            raw_output = out_vec;
        } else {
            let x_ref = TensorRef::from_array_view((self.input_shape, self.input_buf.as_slice()))
                .map_err(|e| e.to_string())?;
            let outputs = self
                .meta
                .session
                .run(ort::inputs![Self::INPUT_NAME => x_ref])
                .map_err(|e| e.to_string())?;
            let (out_shape, out_data) = extract_output_f32(&outputs, Self::OUTPUT_NAME)?;
            if out_shape != [1i64, 50] || !out_data.iter().all(|v| v.is_finite()) {
                return Err("Whole-mouth model returned invalid blendshapes".to_string());
            }
            raw_output = out_data.to_vec();
        }

        let mut values = [0.0f32; 50];
        for (model_idx, &val) in raw_output.iter().enumerate() {
            let schema_idx = self.channel_to_schema_idx[model_idx];
            if (self.valid_mask & (1u64 << schema_idx)) != 0 {
                values[schema_idx] = val.clamp(0.0, 1.0);
            }
        }
        let mut channels = BTreeMap::new();
        for (i, &name) in FACE_CHANNELS.iter().enumerate() {
            if (self.valid_mask & (1u64 << i)) != 0 {
                channels.insert(name.to_string(), values[i]);
            }
        }

        let end = Instant::now();
        let prediction = FacePrediction {
            redon_trigger,
            values,
            channels,
            valid_mask: self.valid_mask,
            schema: SCHEMA,
            timing_ms: TimingMs {
                preprocess: pre.duration_since(start).as_secs_f64() * 1000.0,
                inference: end.duration_since(pre).as_secs_f64() * 1000.0,
                postprocess: 0.0,
                total: end.duration_since(start).as_secs_f64() * 1000.0,
            },
        };
        if self.fonc.is_some() {
            self.last_fonc_prediction = Some(prediction.clone());
        }
        Ok(prediction)
    }
}

impl MouthModel for FaceModel {
    fn head_command(&mut self, action: &str, step: usize) -> Result<usize, String> {
        let fonc = self
            .fonc
            .as_mut()
            .ok_or("Select a FONC-enabled whole-mouth model first")?;
        let personal = self.personal.as_mut().ok_or("Personal head unavailable")?;
        let count = personal.command(action, step, fonc.head.as_ref().unwrap())?;
        if matches!(action, "finish" | "reset") {
            fonc.recompute_reservoir_caches(Some(personal));
        }
        Ok(count)
    }
    fn head_command_v2(&mut self, action: &str, target: Option<&str>) -> Result<Value, String> {
        let fonc = self
            .fonc
            .as_mut()
            .ok_or("Select a FONC-enabled whole-mouth model first")?;
        let personal = self.personal.as_mut().ok_or("Personal head unavailable")?;
        let result = personal.command_v2(action, target, fonc.head.as_ref().unwrap())?;
        if matches!(action, "finish" | "finish_plan" | "reset" | "reset_group") {
            fonc.recompute_reservoir_caches(Some(personal));
        }
        Ok(result)
    }
    fn is_personal_collecting(&self) -> bool {
        self.personal.as_ref().is_some_and(|p| p.collecting())
    }
    fn model_kind(&self) -> &'static str {
        "face50"
    }

    fn describe(&self) -> Value {
        FaceModel::describe(self)
    }

    fn predict(&mut self, gray400: &[u8], ctx: PredictContext) -> Result<ModelOutput, String> {
        Ok(ModelOutput::Face50(self.predict_face(gray400, ctx)?))
    }

    fn reset_state(&mut self) {
        FaceModel::reset_state(self)
    }

    fn is_temporal(&self) -> bool {
        FaceModel::is_temporal(self)
    }
}

// ---------------------------------------------------------------------------
// MouthLinkModel
// ---------------------------------------------------------------------------

pub struct MouthLinkModel {
    meta: OrtSessionMeta,
    channels: Vec<String>,
    width: usize,
    height: usize,
    input_shape: [usize; 4],
}

impl MouthLinkModel {
    pub const INPUT_NAME: &'static str = "frame";
    pub const OUTPUT_NAME: &'static str = "blendshapes";

    pub fn load(checkpoint: impl AsRef<Path>, device: &str) -> Result<Self, String> {
        Self::load_with_options(checkpoint, device, SessionLoadOptions::default())
    }

    pub fn load_with_options(
        checkpoint: impl AsRef<Path>,
        device: &str,
        options: SessionLoadOptions,
    ) -> Result<Self, String> {
        let path = checkpoint.as_ref();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "onnx" {
            return Err("MouthLink requires an ONNX model with adjacent JSON metadata".to_string());
        }
        let meta_path = path.with_extension("json");
        let meta_text = fs::read_to_string(&meta_path)
            .map_err(|e| format!("Failed to read MouthLink metadata {}: {e}", meta_path.display()))?;
        let meta_json: Value = serde_json::from_str(&meta_text)
            .map_err(|e| format!("Invalid JSON in {}: {e}", meta_path.display()))?;
        let obj = meta_json
            .as_object()
            .ok_or_else(|| "MouthLink metadata must be a JSON object".to_string())?;

        let channels = obj
            .get("channels")
            .and_then(parse_string_list)
            .ok_or_else(|| {
                "MouthLink metadata requires unique TongueOut/Left/Right/Up/Down channels"
                    .to_string()
            })?;
        let ch_set: HashSet<&str> = channels.iter().map(|s| s.as_str()).collect();
        let required = [
            "TongueOut",
            "TongueLeft",
            "TongueRight",
            "TongueUp",
            "TongueDown",
        ];
        if ch_set.len() != channels.len() || !required.iter().all(|r| ch_set.contains(r)) {
            return Err(
                "MouthLink metadata requires unique TongueOut/Left/Right/Up/Down channels"
                    .to_string(),
            );
        }

        let width = parse_strict_usize_dim(
            obj.get("width"),
            "MouthLink input dimensions must be between 1 and 400",
        )?;
        let height = parse_strict_usize_dim(
            obj.get("height"),
            "MouthLink input dimensions must be between 1 and 400",
        )?;

        if device.starts_with("torch:") || device.starts_with("torchscript:") {
            return Err("MouthLink supports ONNX Runtime backends only".to_string());
        }

        let input_shape = [1, 1, height, width];
        let mut io_spec = IoSpec {
            fonc_dim: None,
            input_name: Self::INPUT_NAME.to_string(),
            input_shape,
            state_input_name: None,
            state_output_name: None,
            state_shape: None,
            allow_auto_detect_state: false,
        };

        let ort_meta = load_ort_session(path, path, device, &mut io_spec, &options)?;

        let inputs = ort_meta.session.inputs();
        let outputs = ort_meta.session.outputs();
        if inputs.len() != 1
            || !check_outlet_f32_tail(&inputs[0], Self::INPUT_NAME, &[1, height as i64, width as i64])
            || outputs.len() != 1
            || !check_outlet_f32_tail(&outputs[0], Self::OUTPUT_NAME, &[channels.len() as i64])
        {
            return Err("MouthLink ONNX input/output does not match its metadata".to_string());
        }

        let mut model = Self {
            meta: ort_meta,
            channels,
            width,
            height,
            input_shape,
        };
        let zeros = vec![0u8; 400 * 400];
        let _ = model.predict_mouthlink(&zeros)?;
        Ok(model)
    }

    pub fn provider(&self) -> &str {
        &self.meta.provider
    }

    pub fn describe(&self) -> Value {
        let keys: Vec<&str> = MOUTHLINK_CHANNELS.iter().map(|&(k, _)| k).collect();
        json!({
            "engine": self.meta.engine,
            "device": self.meta.device,
            "checkpoint": self.meta.checkpoint,
            "artifact": self.meta.artifact,
            "requested_device": self.meta.requested_device,
            "provider": self.meta.provider,
            "providers": self.meta.providers,
            "available_providers": self.meta.available_providers,
            "fallbacks": self.meta.fallbacks,
            "model_kind": "mouthlink",
            "channels": keys,
            "model_channels": self.channels,
            "image_shape": [400, 400],
            "input_shape": self.input_shape,
            "preprocessing": "Pillow BILINEAR GRAY8 /255; no crop or horizontal flip",
            "direction_range": [0.15, 0.55],
            "out_hysteresis": [0.5, 0.3],
            "personalization": false,
            "temporal_smoothing": false,
            "gpu_device_id": self.meta.gpu_device_id,
            "cpu_threads": self.meta.intra_threads,
            "load_ms": self.meta.load_ms,
        })
    }

    pub fn predict_mouthlink(&mut self, gray400: &[u8]) -> Result<MouthLinkPrediction, String> {
        let start = Instant::now();
        let x = prepare_input(gray400, self.width, self.height)?;
        let pre = Instant::now();

        let expected_len = self.channels.len();
        let raw_output: Vec<f32> = {
            let x_ref = TensorRef::from_array_view((self.input_shape, x.as_slice()))
                .map_err(|e| e.to_string())?;
            let outputs = self
                .meta
                .session
                .run(ort::inputs![Self::INPUT_NAME => x_ref])
                .map_err(|e| e.to_string())?;
            let (out_shape, out_data) = extract_output_f32(&outputs, Self::OUTPUT_NAME)?;
            if out_shape != [1i64, expected_len as i64]
                || !out_data.iter().all(|v| v.is_finite())
            {
                return Err("MouthLink returned invalid blendshapes".to_string());
            }
            out_data.to_vec()
        };

        let mut named = BTreeMap::new();
        for (name, &val) in self.channels.iter().zip(raw_output.iter()) {
            named.insert(name.as_str(), (val as f64).clamp(0.0, 1.0));
        }

        let tongue_out = *named.get("TongueOut").unwrap_or(&0.0);
        let map_dir = |name: &str| -> f64 {
            let v = *named.get(name).unwrap_or(&0.0);
            ((v - 0.15) / 0.4).clamp(0.0, 1.0)
        };

        let end = Instant::now();
        Ok(MouthLinkPrediction {
            out: tongue_out,
            left: map_dir("TongueLeft"),
            right: map_dir("TongueRight"),
            up: map_dir("TongueUp"),
            down: map_dir("TongueDown"),
            roll: map_dir("TongueRoll"),
            present: tongue_out >= 0.5,
            extended: true,
            out_hysteresis: [0.5, 0.3],
            timing_ms: TimingMs {
                preprocess: pre.duration_since(start).as_secs_f64() * 1000.0,
                inference: end.duration_since(pre).as_secs_f64() * 1000.0,
                postprocess: 0.0,
                total: end.duration_since(start).as_secs_f64() * 1000.0,
            },
        })
    }
}

impl MouthModel for MouthLinkModel {
    fn model_kind(&self) -> &'static str {
        "mouthlink"
    }

    fn describe(&self) -> Value {
        MouthLinkModel::describe(self)
    }

    fn predict(&mut self, gray400: &[u8], _ctx: PredictContext) -> Result<ModelOutput, String> {
        Ok(ModelOutput::MouthLink(self.predict_mouthlink(gray400)?))
    }

    fn reset_state(&mut self) {}

    fn is_temporal(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// SegmentationModel (ONNX path of pc-studio/model.py)
// ---------------------------------------------------------------------------

pub struct SegmentationModel {
    meta: OrtSessionMeta,
}

impl SegmentationModel {
    pub const INPUT_NAME: &'static str = "image";
    pub const OUTPUT_NAME: &'static str = "logits";
    pub const INPUT_SHAPE: [usize; 4] = [1, 1, 224, 224];

    pub fn load(checkpoint: impl AsRef<Path>, device: &str) -> Result<Self, String> {
        Self::load_with_options(checkpoint, device, SessionLoadOptions::default())
    }

    pub fn load_with_options(
        checkpoint: impl AsRef<Path>,
        device: &str,
        options: SessionLoadOptions,
    ) -> Result<Self, String> {
        let path = checkpoint.as_ref();
        let artifact = path.with_extension("onnx");
        let mut io_spec = IoSpec {
            fonc_dim: None,
            input_name: Self::INPUT_NAME.to_string(),
            input_shape: Self::INPUT_SHAPE,
            state_input_name: None,
            state_output_name: None,
            state_shape: None,
            allow_auto_detect_state: false,
        };
        let ort_meta = load_ort_session(path, &artifact, device, &mut io_spec, &options)?;

        let inputs = ort_meta.session.inputs();
        let outputs = ort_meta.session.outputs();
        if inputs.len() != 1
            || !check_outlet_f32_tail(&inputs[0], Self::INPUT_NAME, &[1, 224, 224])
            || outputs.len() != 1
            || !check_outlet_f32_tail(&outputs[0], Self::OUTPUT_NAME, &[1, 56, 56])
        {
            return Err(
                "Segmentation ONNX input/output contract does not match image[*,1,224,224] -> logits[*,1,56,56]"
                    .to_string(),
            );
        }

        Ok(Self { meta: ort_meta })
    }

    pub fn provider(&self) -> &str {
        &self.meta.provider
    }

    pub fn describe(&self) -> Value {
        json!({
            "engine": self.meta.engine,
            "device": self.meta.device,
            "checkpoint": self.meta.checkpoint,
            "artifact": self.meta.artifact,
            "requested_device": self.meta.requested_device,
            "provider": self.meta.provider,
            "providers": self.meta.providers,
            "available_providers": self.meta.available_providers,
            "fallbacks": self.meta.fallbacks,
            "model_kind": "segmentation",
            "reference_head": REFERENCE_HEAD,
            "calibration": {
                "left": 0.33,
                "center": 0.66,
                "right": 1.11,
                "deadzone": 0.06,
                "min_area": 100,
                "nose_threshold": 0.94,
                "min_nose_area": 50,
                "angle_min": 0.0,
                "angle_max": 1.7,
                "mask_threshold": 0.5,
            },
            "channels": ["out", "left", "right"],
            "unsupported_channels": ["up", "down"],
            "image_shape": [400, 400],
            "mask_shape": [56, 56],
            "coordinate_space": "centroid/nose [x,y] in original 400x400 image pixels",
            "temporal_smoothing": false,
            "gpu_device_id": self.meta.gpu_device_id,
            "cpu_threads": self.meta.intra_threads,
            "precision": "float32; CUDA TF32 disabled",
            "load_ms": self.meta.load_ms,
        })
    }

    pub fn predict_segmentation(&mut self, gray400: &[u8]) -> Result<SegmentationPrediction, String> {
        let start = Instant::now();
        let frame200 = downsample400(gray400)?;
        let x = to_segmentation_input(&frame200)?;
        let pre = Instant::now();

        let logits: Vec<f32> = {
            let x_ref = TensorRef::from_array_view((Self::INPUT_SHAPE, x.as_slice()))
                .map_err(|e| e.to_string())?;
            let outputs = self
                .meta
                .session
                .run(ort::inputs![Self::INPUT_NAME => x_ref])
                .map_err(|e| e.to_string())?;
            let (out_shape, out_data) = extract_output_f32(&outputs, Self::OUTPUT_NAME)?;
            if out_shape != [1i64, 1, 56, 56] {
                return Err("Segmentation model returned invalid logits shape".to_string());
            }
            out_data.to_vec()
        };

        if logits.len() != 56 * 56 {
            return Err("Segmentation model returned invalid logits size".to_string());
        }
        let mut prob56 = Vec::with_capacity(56 * 56);
        for &l in &logits {
            prob56.push(1.0f32 / (1.0f32 + (-l).exp()));
        }
        let infer = Instant::now();
        let geom = geometry(&frame200, &prob56)?;
        let end = Instant::now();

        Ok(SegmentationPrediction {
            geometry: geom,
            engine: self.meta.engine.clone(),
            device: self.meta.device.clone(),
            timing_ms: TimingMs {
                preprocess: pre.duration_since(start).as_secs_f64() * 1000.0,
                inference: infer.duration_since(pre).as_secs_f64() * 1000.0,
                postprocess: end.duration_since(infer).as_secs_f64() * 1000.0,
                total: end.duration_since(start).as_secs_f64() * 1000.0,
            },
        })
    }
}

impl MouthModel for SegmentationModel {
    fn model_kind(&self) -> &'static str {
        "segmentation"
    }

    fn describe(&self) -> Value {
        SegmentationModel::describe(self)
    }

    fn predict(&mut self, gray400: &[u8], _ctx: PredictContext) -> Result<ModelOutput, String> {
        Ok(ModelOutput::Segmentation(
            self.predict_segmentation(gray400)?,
        ))
    }

    fn reset_state(&mut self) {}

    fn is_temporal(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// LoadedModel enum
// ---------------------------------------------------------------------------

pub enum LoadedModel {
    Face50(FaceModel),
    MouthLink(MouthLinkModel),
    Segmentation(SegmentationModel),
}

impl LoadedModel {
    pub fn load(model_kind: &str, checkpoint: &str, device: &str) -> Result<Self, String> {
        Self::load_with_options(model_kind, checkpoint, device, SessionLoadOptions::default())
    }

    pub fn load_with_options(
        model_kind: &str,
        checkpoint: &str,
        device: &str,
        options: SessionLoadOptions,
    ) -> Result<Self, String> {
        match model_kind {
            "face50" => Ok(Self::Face50(FaceModel::load_with_options(
                checkpoint, device, options,
            )?)),
            "mouthlink" => Ok(Self::MouthLink(MouthLinkModel::load_with_options(
                checkpoint, device, options,
            )?)),
            "segmentation" => Ok(Self::Segmentation(SegmentationModel::load_with_options(
                checkpoint, device, options,
            )?)),
            other => Err(format!("Unknown model kind: {other}")),
        }
    }
}

impl MouthModel for LoadedModel {
    fn head_command(&mut self, action: &str, step: usize) -> Result<usize, String> {
        match self {
            Self::Face50(m) => m.head_command(action, step),
            _ => Err("Select a FONC-enabled whole-mouth model first".into()),
        }
    }
    fn head_command_v2(&mut self, action: &str, target: Option<&str>) -> Result<Value, String> {
        match self {
            Self::Face50(m) => m.head_command_v2(action, target),
            _ => Err("Select a FONC-enabled whole-mouth model first".into()),
        }
    }
    fn is_personal_collecting(&self) -> bool {
        match self {
            Self::Face50(m) => m.is_personal_collecting(),
            _ => false,
        }
    }
    fn model_kind(&self) -> &'static str {
        match self {
            LoadedModel::Face50(_) => "face50",
            LoadedModel::MouthLink(_) => "mouthlink",
            LoadedModel::Segmentation(_) => "segmentation",
        }
    }

    fn describe(&self) -> Value {
        match self {
            LoadedModel::Face50(m) => m.describe(),
            LoadedModel::MouthLink(m) => m.describe(),
            LoadedModel::Segmentation(m) => m.describe(),
        }
    }

    fn predict(&mut self, gray400: &[u8], ctx: PredictContext) -> Result<ModelOutput, String> {
        match self {
            LoadedModel::Face50(m) => m.predict(gray400, ctx),
            LoadedModel::MouthLink(m) => m.predict(gray400, ctx),
            LoadedModel::Segmentation(m) => m.predict(gray400, ctx),
        }
    }

    fn reset_state(&mut self) {
        match self {
            LoadedModel::Face50(m) => m.reset_state(),
            LoadedModel::MouthLink(m) => m.reset_state(),
            LoadedModel::Segmentation(m) => m.reset_state(),
        }
    }

    fn is_temporal(&self) -> bool {
        match self {
            LoadedModel::Face50(m) => m.is_temporal(),
            LoadedModel::MouthLink(m) => m.is_temporal(),
            LoadedModel::Segmentation(m) => m.is_temporal(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deterministic_gray400() -> Vec<u8> {
        // Deterministic pseudo-random pattern using xorshift64 so tests have rich high-frequency content
        let mut x: u64 = 0x1234_5678_9abc_def0;
        let mut img = vec![0u8; 400 * 400];
        for px in &mut img {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *px = (x & 0xff) as u8;
        }
        img
    }

    #[test]
    fn downsample400_exact_rounding() {
        let mut img = vec![0u8; 400 * 400];
        // Top-left 2x2 block: [1, 1, 0, 0] -> (2 + 2) >> 2 = 1
        img[0] = 1;
        img[1] = 1;
        // Next 2x2 block: [255, 255, 255, 255] -> (1020 + 2) >> 2 = 255
        img[2] = 255;
        img[3] = 255;
        img[402] = 255;
        img[403] = 255;
        let ds = downsample400(&img).unwrap();
        assert_eq!(ds.len(), 200 * 200);
        assert_eq!(ds[0], 1);
        assert_eq!(ds[1], 255);
        assert_eq!(ds[2], 0);
    }

    #[test]
    fn prepare_input_handles_identity_and_non_flip() {
        let img = deterministic_gray400();
        let same = prepare_input(&img, 400, 400).unwrap();
        assert_eq!(same.len(), 400 * 400);
        for (a, &b) in same.iter().zip(img.iter()) {
            assert_eq!(*a, (b as f32) / 255.0);
        }

        let r160 = prepare_input(&img, 160, 160).unwrap();
        assert_eq!(r160.len(), 160 * 160);
        // Flip horizontally and verify prepare_input does not flip
        let mut flipped = vec![0u8; 400 * 400];
        for y in 0..400 {
            for x in 0..400 {
                flipped[y * 400 + x] = img[y * 400 + (399 - x)];
            }
        }
        assert_ne!(r160, prepare_input(&flipped, 160, 160).unwrap());
    }

    #[test]
    fn geometry_thresholds_and_angle_calculation() {
        let mut frame200 = vec![0u8; 200 * 200];
        // Bright nose region (>= 0.94 -> >= 240): 10x10 block at x=50..60, y=50..60 (100 pixels)
        for y in 50..60 {
            for x in 50..60 {
                frame200[y * 200 + x] = 250;
            }
        }
        // Tongue probability mask: 12x12 = 144 pixels at x=30..42, y=30..42 in 56x56 space
        let mut prob56 = vec![0.0f32; 56 * 56];
        for y in 30..42 {
            for x in 30..42 {
                prob56[y * 56 + x] = 0.9;
            }
        }
        let geom = geometry(&frame200, &prob56).unwrap();
        assert!(geom.present);
        assert_eq!(geom.mask_area, 144);
        assert_eq!(geom.nose_area, 100);
        assert!(geom.raw);
        assert!(geom.angle.is_some());
        assert!(geom.centroid.is_some());
        assert!(geom.nose.is_some());
        // Check angle is ~atan2(74.2857, 74.2857) = pi/4 ~ 0.7854 (right of center 0.66)
        let ang = geom.angle.unwrap();
        assert!((ang - std::f64::consts::FRAC_PI_4).abs() < 0.02);
        assert!(geom.right > 0.0);
        assert_eq!(geom.left, 0.0);
        assert_eq!(geom.out, 1.0);
    }

    #[test]
    fn device_spec_rejects_torch_and_invalid_devices() {
        assert!(parse_device_spec("torch:cuda").is_err());
        assert!(parse_device_spec("torchscript:cpu").is_err());
        assert!(parse_device_spec("onnxgraph:cpu").is_err());
        assert!(parse_device_spec("onnxgraph:dml").is_err());
        assert!(parse_device_spec("onnxgraph:auto").is_err());
        assert!(parse_device_spec("bogus").is_err());
        assert_eq!(
            parse_device_spec("auto").unwrap(),
            ("onnx".to_string(), "auto".to_string())
        );
        assert_eq!(
            parse_device_spec("onnx:auto").unwrap(),
            ("onnx".to_string(), "auto".to_string())
        );
        assert_eq!(
            parse_device_spec("cuda").unwrap(),
            ("onnx".to_string(), "cuda".to_string())
        );
        assert_eq!(
            parse_device_spec("onnx:cuda").unwrap(),
            ("onnx".to_string(), "cuda".to_string())
        );
        assert_eq!(
            parse_device_spec("onnxgraph:cuda").unwrap(),
            ("onnx".to_string(), "cuda".to_string())
        );
        assert_eq!(
            parse_device_spec("onnxgraph").unwrap(),
            ("onnx".to_string(), "cuda".to_string())
        );
    }

    #[test]
    fn provider_plan_prefers_dml_then_cuda_then_openvino_then_cpu() {
        let all: Vec<String> = [
            "CUDAExecutionProvider",
            "OpenVINOExecutionProvider",
            "DmlExecutionProvider",
            "CPUExecutionProvider",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let (plan, is_auto) = plan_provider_choices("auto", &all).unwrap();
        assert!(is_auto);
        assert_eq!(
            plan,
            vec![
                ("onnx".to_string(), "dml".to_string()),
                ("onnx".to_string(), "cuda".to_string()),
                ("onnx".to_string(), "openvino".to_string()),
                ("onnx".to_string(), "cpu".to_string()),
            ]
        );

        // CUDA-swapped runtime (no DirectML) falls through cleanly to cuda -> cpu.
        let cuda_only: Vec<String> = ["CUDAExecutionProvider", "CPUExecutionProvider"]
            .into_iter()
            .map(String::from)
            .collect();
        let (plan, is_auto) = plan_provider_choices("auto", &cuda_only).unwrap();
        assert!(is_auto);
        assert_eq!(
            plan,
            vec![
                ("onnx".to_string(), "cuda".to_string()),
                ("onnx".to_string(), "cpu".to_string()),
            ]
        );

        // Explicit cuda and legacy onnxgraph map cleanly to ("onnx", "cuda").
        for req in ["cuda", "onnx:cuda", "onnxgraph:cuda", "onnxgraph"] {
            let (plan, is_auto) = plan_provider_choices(req, &all).unwrap();
            assert!(!is_auto);
            assert_eq!(plan, vec![("onnx".to_string(), "cuda".to_string())]);
        }

        // Empty available providers for auto returns Err.
        assert!(plan_provider_choices("auto", &[]).is_err());
    }

    #[test]
    fn strip_win_verbatim_prefix_preserves_unc_paths() {
        #[cfg(windows)]
        {
            assert_eq!(
                strip_win_verbatim_prefix_str(r"\\?\UNC\fileserver\share\model.onnx"),
                r"\\fileserver\share\model.onnx"
            );
            assert_eq!(
                strip_win_verbatim_prefix_str(r"\\?\unc\fileserver\share\model.onnx"),
                r"\\fileserver\share\model.onnx"
            );
            assert_eq!(
                strip_win_verbatim_prefix_str(r"\\?\C:\models\face.onnx"),
                r"C:\models\face.onnx"
            );
            assert_eq!(
                strip_win_verbatim_prefix_str(r"\\fileserver\share\model.onnx"),
                r"\\fileserver\share\model.onnx"
            );
        }
        assert_eq!(
            strip_win_verbatim_prefix_str("models/face.onnx"),
            "models/face.onnx"
        );
    }

    #[test]
    fn lookup_output_returns_err_instead_of_panicking_on_missing_or_empty_name() {
        let mut map = BTreeMap::new();
        map.insert("other".to_string(), 42u32);
        assert_eq!(*lookup_output(|k| map.get(k), "other").unwrap(), 42u32);

        let missing_err = lookup_output(|k| map.get(k), "logits").unwrap_err();
        assert!(
            missing_err.contains("'logits' is missing"),
            "unexpected error: {missing_err}"
        );

        let empty_err = lookup_output(|k| map.get(k), "").unwrap_err();
        assert!(
            empty_err.contains("cannot be empty"),
            "unexpected error: {empty_err}"
        );
    }

    #[test]
    fn face_manifest_validation_enforces_schema_channels_and_mask() {
        let base = json!({
            "schema": SCHEMA,
            "channels": FACE_CHANNELS.as_slice(),
            "width": 160,
            "height": 160,
            "trained_channels": ["TongueOut", "TongueLeft"],
            "validated_channels": ["TongueOut", "TongueLeft"],
            "valid_mask": (1u64 << channel_index("TongueOut").unwrap())
                | (1u64 << channel_index("TongueLeft").unwrap()),
        });
        assert!(parse_face_manifest(&base).is_ok());

        // Bad schema
        let mut bad = base.clone();
        bad["schema"] = json!("legacy44");
        assert!(parse_face_manifest(&bad).unwrap_err().contains("schema"));

        // Duplicate / unknown trained_channels
        let mut bad = base.clone();
        bad["trained_channels"] = json!(["MadeUp"]);
        assert!(parse_face_manifest(&bad)
            .unwrap_err()
            .contains("trained_channels"));

        // validated_channels not subset of trained_channels
        let mut bad = base.clone();
        bad["validated_channels"] = json!(["JawOpen"]);
        assert!(parse_face_manifest(&bad)
            .unwrap_err()
            .contains("validated_channels"));

        // valid_mask bool / negative / string / unvalidated bit
        for bad_mask in [
            json!(true),
            json!(-1),
            json!("1"),
            json!(1u64 << channel_index("JawOpen").unwrap()),
        ] {
            let mut bad = base.clone();
            bad["valid_mask"] = bad_mask;
            assert!(parse_face_manifest(&bad).unwrap_err().contains("valid_mask"));
        }

        // Temporal manifest validation
        let mut temporal = base.clone();
        temporal["temporal"] = json!({
            "kind": "gru_stateful",
            "state_input": "h_in",
            "state_output": "h_out",
            "state_shape": [1, 64]
        });
        let parsed = parse_face_manifest(&temporal).unwrap();
        assert_eq!(parsed.temporal_kind, "gru_stateful");
        assert_eq!(parsed.state_shape, Some([1, 64]));
    }

    #[test]
    fn temporal_state_reset_checks_stale_and_nonpositive_dt_within_same_session() {
        let t0: u64 = 10_000_000_000;
        let stale_ms = 120.0;

        // Missing state always resets.
        assert!(FaceModel::should_reset_temporal_state(
            false,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0 + 11_111_111),
            },
        ));

        // Same session with normal advancing dt (0 < dt <= stale_ms) keeps state.
        assert!(!FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0 + 11_111_111),
            },
        ));

        // Same session at exact stale_ms boundary keeps state.
        assert!(!FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0 + 120_000_000),
            },
        ));

        // Same session with dt > stale_ms MUST reset state!
        assert!(FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0 + 120_000_001),
            },
        ));

        // Same session with duplicate timestamp (dt == 0) MUST reset state!
        assert!(FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0),
            },
        ));

        // Same session with backwards timestamp (dt < 0) MUST reset state!
        assert!(FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(1),
                source_ns: Some(t0 - 1_000_000),
            },
        ));

        // Session change resets even when dt is valid.
        assert!(FaceModel::should_reset_temporal_state(
            true,
            Some(1),
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: Some(2),
                source_ns: Some(t0 + 11_111_111),
            },
        ));

        // No session_id still checks dt.
        assert!(!FaceModel::should_reset_temporal_state(
            true,
            None,
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: None,
                source_ns: Some(t0 + 20_000_000),
            },
        ));
        assert!(FaceModel::should_reset_temporal_state(
            true,
            None,
            Some(t0),
            PredictContext {
                stale_ms,
                session_id: None,
                source_ns: Some(t0 + 200_000_000),
            },
        ));
    }

    #[test]
    fn prepare_input_matches_python_pillow_when_available() {
        let python = match std::env::var("PICOET_TEST_PYTHON") {
            Ok(p) if !p.trim().is_empty() => p,
            _ => return,
        };
        if !Path::new(&python).is_file() {
            return;
        }
        let img = deterministic_gray400();
        let tmp = tempfile::tempdir().unwrap();
        let raw_path = tmp.path().join("in400.bin");
        fs::write(&raw_path, &img).unwrap();

        let script = r#"
import sys, numpy as np
from PIL import Image
raw = np.fromfile(sys.argv[1], dtype=np.uint8).reshape(400, 400)
out_dir = sys.argv[2]
for sz in (384, 224, 160, 400):
    arr = np.asarray(Image.fromarray(raw).resize((sz, sz), Image.Resampling.BILINEAR), dtype=np.uint8)
    arr.tofile(f"{out_dir}/pil_{sz}.bin")
"#;
        let status = std::process::Command::new(&python)
            .args([
                "-B",
                "-X",
                "utf8",
                "-c",
                script,
                raw_path.to_str().unwrap(),
                tmp.path().to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "Python Pillow reference script failed");

        for sz in [384usize, 224, 160, 400] {
            let expected_u8 = fs::read(tmp.path().join(format!("pil_{sz}.bin"))).unwrap();
            let actual_u8 = resize_pillow_bilinear_gray8(&img, 400, 400, sz, sz).unwrap();
            assert_eq!(
                actual_u8, expected_u8,
                "Pixel mismatch vs Pillow BILINEAR at 400->{sz}"
            );
            let actual_f32 = prepare_input(&img, sz, sz).unwrap();
            let expected_f32: Vec<f32> = expected_u8.iter().map(|&b| (b as f32) / 255.0).collect();
            assert_eq!(actual_f32, expected_f32);
        }
    }

    #[test]
    fn real_onnx_face50_model_loads_and_infers_when_present() {
        let (Ok(model_env), Ok(ort_env)) = (
            std::env::var("PICOET_TEST_ONNX_MODEL"),
            std::env::var("PICOET_TEST_ORT_DLL"),
        ) else {
            return;
        };
        let model_path = Path::new(model_env.trim());
        let ort_dll = Path::new(ort_env.trim());
        if model_env.trim().is_empty()
            || ort_env.trim().is_empty()
            || !model_path.is_file()
            || !ort_dll.is_file()
        {
            return;
        }
        std::env::set_var("ORT_DYLIB_PATH", ort_dll);

        let mut model = FaceModel::load(model_path, "cpu").expect("FaceModel CPU load failed");
        assert_eq!(model.provider(), "CPUExecutionProvider");

        let desc = model.describe();
        assert_eq!(desc["model_kind"], "face50");
        assert_eq!(desc["schema"], SCHEMA);

        let img = vec![128u8; 400 * 400];
        let pred = model
            .predict_face(&img, PredictContext::default())
            .expect("FaceModel CPU predict failed");
        assert_eq!(pred.schema, SCHEMA);
        assert!(pred.values.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)));
        assert!(pred.timing_ms.total >= 0.0);

        // Also exercise LoadedModel + auto provider selection and compare outputs to CPU
        let mut auto_model =
            LoadedModel::load("face50", model_path.to_str().unwrap(), "auto")
                .expect("LoadedModel auto load failed");
        let auto_desc = auto_model.describe();
        assert_eq!(auto_desc["model_kind"], "face50");
        let ModelOutput::Face50(auto_pred) = auto_model
            .predict(&img, PredictContext::default())
            .expect("LoadedModel auto predict failed")
        else {
            panic!("Expected Face50 output");
        };
        let max_diff = pred
            .values
            .iter()
            .zip(auto_pred.values.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(
            max_diff < 1e-3,
            "auto provider ({}) diverged from CPU by {max_diff}",
            auto_desc["provider"]
        );
    }

    #[test]
    fn to_segmentation_input_preserves_constants_and_bounds() {
        let zeros = vec![0u8; 200 * 200];
        let out0 = to_segmentation_input(&zeros).unwrap();
        assert_eq!(out0.len(), 224 * 224);
        assert!(out0.iter().all(|&v| v == 0.0));

        let full = vec![255u8; 200 * 200];
        let out1 = to_segmentation_input(&full).unwrap();
        assert!(out1.iter().all(|&v| (v - 1.0).abs() < 1e-6));
    }

    #[test]
    fn mouthlink_and_face_reject_bad_extension_metadata_and_torch() {
        let tmp = tempfile::tempdir().unwrap();
        let bad_ext = tmp.path().join("model.pt");
        assert!(FaceModel::load(&bad_ext, "cpu")
            .err()
            .unwrap()
            .contains("ONNX"));
        assert!(MouthLinkModel::load(&bad_ext, "cpu")
            .err()
            .unwrap()
            .contains("ONNX"));

        // MouthLink missing required tongue channel & duplicate channel
        let onnx_path = tmp.path().join("ml.onnx");
        fs::write(&onnx_path, b"not-used-before-meta").unwrap();
        fs::write(
            onnx_path.with_extension("json"),
            json!({"width": 160, "height": 160, "channels": ["TongueOut", "TongueLeft"]})
                .to_string(),
        )
        .unwrap();
        assert!(MouthLinkModel::load(&onnx_path, "cpu")
            .err()
            .unwrap()
            .contains("unique TongueOut"));

        // MouthLink rejects torch:cpu
        fs::write(
            onnx_path.with_extension("json"),
            json!({
                "width": 160,
                "height": 160,
                "channels": ["TongueOut", "TongueLeft", "TongueRight", "TongueUp", "TongueDown"]
            })
            .to_string(),
        )
        .unwrap();
        assert!(MouthLinkModel::load(&onnx_path, "torch:cpu")
            .err()
            .unwrap()
            .contains("ONNX Runtime"));
    }

    #[test]
    fn classify_ort_load_error_distinguishes_incompatible_from_missing_dep() {
        let missing_api = ort::LoadDynamicError::MissingApi {
            path: PathBuf::from("onnxruntime.dll"),
        };
        assert_eq!(
            classify_ort_load_error(&missing_api, true).0,
            OrtLoadFailureKind::Incompatible
        );
        let bad_ver = ort::LoadDynamicError::BadVersion {
            version_str: "1.12.0".into(),
            path: PathBuf::from("onnxruntime.dll"),
        };
        assert_eq!(
            classify_ort_load_error(&bad_ver, true).0,
            OrtLoadFailureKind::Incompatible
        );
        assert_eq!(
            classify_ort_load_error(&ort::LoadDynamicError::InvalidVersionString, true).0,
            OrtLoadFailureKind::Incompatible
        );
    }

    #[test]
    fn mouth_model_trait_object_supports_mock_injection() {
        struct MockModel {
            resets: usize,
        }
        impl MouthModel for MockModel {
            fn model_kind(&self) -> &'static str {
                "face50"
            }
            fn describe(&self) -> Value {
                json!({"model_kind": "face50", "mock": true})
            }
            fn predict(&mut self, gray400: &[u8], _ctx: PredictContext) -> Result<ModelOutput, String> {
                if gray400.len() != 400 * 400 {
                    return Err("bad size".to_string());
                }
                Ok(ModelOutput::Face50(FacePrediction {
                    redon_trigger: false,
                    values: [0.0; 50],
                    channels: BTreeMap::new(),
                    valid_mask: 0,
                    schema: SCHEMA,
                    timing_ms: TimingMs::default(),
                }))
            }
            fn reset_state(&mut self) {
                self.resets += 1;
            }
            fn is_temporal(&self) -> bool {
                false
            }
        }

        let mut boxed: Box<dyn MouthModel> = Box::new(MockModel { resets: 0 });
        assert_eq!(boxed.model_kind(), "face50");
        assert!(!boxed.is_temporal());
        boxed.reset_state();
        let out = boxed
            .predict(&vec![0u8; 400 * 400], PredictContext::default())
            .unwrap();
        assert!(matches!(out, ModelOutput::Face50(_)));
    }

    #[test]
    fn resolve_intra_threads_uses_auto_formula_for_cpu_and_one_for_gpu() {
        // CPU auto: min(4, max(2, logical_cpus / 2))
        assert_eq!(resolve_intra_threads("cpu", 0, 2), 2);
        assert_eq!(resolve_intra_threads("cpu", 0, 4), 2);
        assert_eq!(resolve_intra_threads("cpu", 0, 6), 3);
        assert_eq!(resolve_intra_threads("cpu", 0, 8), 4);
        assert_eq!(resolve_intra_threads("cpu", 0, 16), 4);
        assert_eq!(resolve_intra_threads("cpu", 0, 32), 4);
        // Explicit CPU override
        assert_eq!(resolve_intra_threads("cpu", 1, 16), 1);
        assert_eq!(resolve_intra_threads("cpu", 6, 16), 6);
        // GPU providers always stay 1 intra-op thread so CPU helper ops don't spawn extra threads
        assert_eq!(resolve_intra_threads("dml", 0, 16), 1);
        assert_eq!(resolve_intra_threads("dml", 8, 16), 1);
        assert_eq!(resolve_intra_threads("cuda", 0, 16), 1);
        assert_eq!(resolve_intra_threads("cuda", 8, 16), 1);
        assert_eq!(resolve_intra_threads("openvino", 0, 16), 1);
    }

    #[test]
    fn gpu_adapter_classification_filtering_and_dml_selection() {
        let rtx = classify_gpu_adapter(
            0,
            "NVIDIA GeForce RTX 4090".into(),
            0x10DE,
            24 * 1024 * 1024 * 1024,
            0,
        );
        assert!(!rtx.is_integrated);
        assert!(!rtx.is_software);
        assert_eq!(rtx.vram_mb, 24576);

        let intel_igpu = classify_gpu_adapter(
            1,
            "Intel(R) UHD Graphics 770".into(),
            0x8086,
            128 * 1024 * 1024,
            0,
        );
        assert!(intel_igpu.is_integrated);
        assert!(!intel_igpu.is_software);

        let amd_igpu = classify_gpu_adapter(
            2,
            "AMD Radeon(TM) Graphics".into(),
            0x1002,
            512 * 1024 * 1024,
            0,
        );
        assert!(amd_igpu.is_integrated);
        assert!(!amd_igpu.is_software);

        let warp = classify_gpu_adapter(
            3,
            "Microsoft Basic Render Driver".into(),
            0x1414,
            0,
            2,
        );
        assert!(warp.is_software);
        assert!(!warp.is_integrated);

        let amd_780m = classify_gpu_adapter(
            4,
            "AMD Radeon 780M Graphics".into(),
            0x1002,
            4096 * 1024 * 1024,
            0,
        );
        assert!(amd_780m.is_integrated);
        assert!(!amd_780m.is_software);

        let virtual_disp = classify_gpu_adapter(
            5,
            "Virtual Desktop Monitor".into(),
            0x0000,
            0,
            0,
        );
        assert!(virtual_disp.is_software);
        assert!(!virtual_disp.is_integrated);

        // Filtering removes software WARP & virtual display drivers when hardware adapters exist, preserving original DXGI ids.
        let filtered = filter_gpu_adapters(vec![
            virtual_disp.clone(),
            warp.clone(),
            rtx.clone(),
            intel_igpu.clone(),
        ]);
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].id, 0);
        assert_eq!(filtered[1].id, 1);

        // If only software adapters exist (e.g. headless VM), keep software fallback.
        let sw_only = filter_gpu_adapters(vec![warp.clone()]);
        assert_eq!(sw_only.len(), 1);
        assert!(sw_only[0].is_software);

        // DirectML device id resolution
        assert_eq!(resolve_dml_device_id(1, &filtered), 1);
        assert_eq!(resolve_dml_device_id(0, &filtered), 0);
        assert_eq!(resolve_dml_device_id(-1, &filtered), 0);
        assert_eq!(resolve_dml_device_id(-1, &[intel_igpu.clone()]), 1);
        assert_eq!(resolve_dml_device_id(-1, &[]), 0);
    }

    #[cfg(windows)]
    #[test]
    fn dxgi_enumerate_gpu_adapters_succeeds_on_windows() {
        let t0 = Instant::now();
        let adapters = enumerate_gpu_adapters();
        let elapsed_us = t0.elapsed().as_micros();
        println!("DXGI adapters ({elapsed_us} us): {adapters:?}");
        assert!(
            !adapters.is_empty(),
            "Expected at least one DXGI adapter on Windows"
        );
        for a in &adapters {
            assert!(a.id >= 0);
            assert!(!a.name.is_empty());
        }
        // If any hardware GPU is present, WARP software adapters must be filtered out.
        if adapters.iter().any(|a| !a.is_software) {
            assert!(adapters.iter().all(|a| !a.is_software));
        }
    }

    #[test]
    fn prepare_input_into_reuses_buffer_without_reallocation() {
        let img1 = deterministic_gray400();
        let img2 = vec![128u8; 400 * 400];
        let mut buf = vec![0.0f32; 400 * 400];
        let orig_ptr = buf.as_ptr();
        let orig_cap = buf.capacity();

        prepare_input_into(&img1, 400, 400, &mut buf).unwrap();
        assert_eq!(buf.as_ptr(), orig_ptr);
        assert_eq!(buf.capacity(), orig_cap);
        assert_eq!(buf, prepare_input(&img1, 400, 400).unwrap());

        prepare_input_into(&img2, 400, 400, &mut buf).unwrap();
        assert_eq!(buf.as_ptr(), orig_ptr);
        assert_eq!(buf.capacity(), orig_cap);
        assert!((buf[0] - 128.0 / 255.0).abs() < 1e-6);
    }
}
