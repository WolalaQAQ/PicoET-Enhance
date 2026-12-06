use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use prost::encoding::{WireType, decode_key, decode_varint, encode_key, encode_varint, skip_field};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// ONNX TensorProto DataType enum values we care about.
pub const ONNX_DTYPE_FLOAT: i32 = 1;
pub const ONNX_DTYPE_INT32: i32 = 6;
pub const ONNX_DTYPE_INT64: i32 = 7;

#[derive(Debug, Clone)]
pub struct OnnxTensor {
    pub name: String,
    pub dims: Vec<i64>,
    pub data_type: i32,
    pub float_data: Vec<f32>,
    pub int64_data: Vec<i64>,
}

impl OnnxTensor {
    pub fn checked_numel(&self) -> Result<usize> {
        let mut acc: usize = 1;
        for &d in &self.dims {
            if d < 0 {
                bail!("Tensor '{}' has negative dimension {}", self.name, d);
            }
            acc = acc
                .checked_mul(d as usize)
                .ok_or_else(|| anyhow::anyhow!("Tensor '{}' dimension product overflow", self.name))?;
        }
        Ok(acc)
    }

    pub fn numel(&self) -> usize {
        self.checked_numel().unwrap_or(0)
    }

    pub fn as_f32(&self) -> Result<&[f32]> {
        if self.data_type != ONNX_DTYPE_FLOAT {
            bail!(
                "Tensor '{}' has data_type={}, expected FLOAT ({})",
                self.name,
                self.data_type,
                ONNX_DTYPE_FLOAT
            );
        }
        let expected = self.checked_numel()?;
        if self.float_data.len() != expected {
            bail!(
                "Tensor '{}' float payload length {} does not match dims {:?} (expected {})",
                self.name,
                self.float_data.len(),
                self.dims,
                expected
            );
        }
        if !self.float_data.iter().all(|v| v.is_finite()) {
            bail!("Tensor '{}' contains non-finite float values (NaN or Inf)", self.name);
        }
        Ok(&self.float_data)
    }
}

/// Extracted ONNX weights (all initializers + Constant node tensors).
#[derive(Debug, Clone)]
pub struct OnnxWeights {
    pub initializers: HashMap<String, OnnxTensor>,
    pub initializer_order: Vec<String>,
    pub constants: HashMap<String, OnnxTensor>,
    pub op_types: HashSet<String>,
    pub op_counts: HashMap<String, usize>,
    pub node_count: usize,
}

impl OnnxWeights {
    pub fn get_f32(&self, name: &str) -> Result<&OnnxTensor> {
        if let Some(t) = self.initializers.get(name) {
            let _ = t.as_f32()?;
            return Ok(t);
        }
        if let Some(t) = self.constants.get(name) {
            let _ = t.as_f32()?;
            return Ok(t);
        }
        bail!("ONNX tensor '{}' not found in initializers or Constant nodes", name)
    }
}

/// Helper to read a length-delimited byte slice from a protobuf buffer.
fn read_len_delimited<'a>(buf: &mut &'a [u8]) -> Result<&'a [u8]> {
    let len = decode_varint(buf).context("failed to decode length-delimited varint")? as usize;
    if buf.len() < len {
        bail!("unexpected EOF in length-delimited field: need {}, have {}", len, buf.len());
    }
    let slice = &buf[..len];
    *buf = &buf[len..];
    Ok(slice)
}

/// Parse an ONNX TensorProto from raw protobuf bytes.
fn parse_tensor_proto(mut buf: &[u8]) -> Result<OnnxTensor> {
    let mut name = String::new();
    let mut dims: Vec<i64> = Vec::new();
    let mut data_type: i32 = 0;
    let mut float_data_field: Vec<f32> = Vec::new();
    let mut int64_data_field: Vec<i64> = Vec::new();
    let mut raw_data: Option<&[u8]> = None;

    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf).context("TensorProto decode_key")?;
        match (tag, wire_type) {
            // field 1: repeated int64 dims
            (1, WireType::Varint) => {
                let v = decode_varint(&mut buf)? as i64;
                dims.push(v);
            }
            (1, WireType::LengthDelimited) => {
                let mut packed = read_len_delimited(&mut buf)?;
                while !packed.is_empty() {
                    dims.push(decode_varint(&mut packed)? as i64);
                }
            }
            // field 2: int32 data_type
            (2, WireType::Varint) => {
                data_type = decode_varint(&mut buf)? as i32;
            }
            // field 4: repeated float float_data
            (4, WireType::ThirtyTwoBit) => {
                if buf.len() < 4 {
                    bail!("EOF reading float_data");
                }
                let val = f32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                buf = &buf[4..];
                float_data_field.push(val);
            }
            (4, WireType::LengthDelimited) => {
                let packed = read_len_delimited(&mut buf)?;
                if packed.len() % 4 != 0 {
                    bail!("packed float_data length {} not divisible by 4", packed.len());
                }
                for chunk in packed.chunks_exact(4) {
                    float_data_field.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
            // field 7: repeated int64 int64_data
            (7, WireType::Varint) => {
                int64_data_field.push(decode_varint(&mut buf)? as i64);
            }
            (7, WireType::LengthDelimited) => {
                let mut packed = read_len_delimited(&mut buf)?;
                while !packed.is_empty() {
                    int64_data_field.push(decode_varint(&mut packed)? as i64);
                }
            }
            // field 8: string name
            (8, WireType::LengthDelimited) => {
                let s = read_len_delimited(&mut buf)?;
                name = std::str::from_utf8(s).context("invalid UTF-8 in TensorProto.name")?.to_string();
            }
            // field 9: bytes raw_data
            (9, WireType::LengthDelimited) => {
                raw_data = Some(read_len_delimited(&mut buf)?);
            }
            _ => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                    .context("skip TensorProto field")?;
            }
        }
    }

    let mut float_data = float_data_field;
    let mut int64_data = int64_data_field;
    if let Some(raw) = raw_data {
        match data_type {
            ONNX_DTYPE_FLOAT => {
                if raw.len() % 4 != 0 {
                    bail!("TensorProto '{}' raw_data len {} not divisible by 4", name, raw.len());
                }
                float_data.clear();
                float_data.reserve(raw.len() / 4);
                for chunk in raw.chunks_exact(4) {
                    float_data.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
            ONNX_DTYPE_INT64 => {
                if raw.len() % 8 != 0 {
                    bail!("TensorProto '{}' raw_data len {} not divisible by 8", name, raw.len());
                }
                int64_data.clear();
                int64_data.reserve(raw.len() / 8);
                for chunk in raw.chunks_exact(8) {
                    int64_data.push(i64::from_le_bytes([
                        chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                    ]));
                }
            }
            _ => {}
        }
    }

    let tensor = OnnxTensor {
        name,
        dims,
        data_type,
        float_data,
        int64_data,
    };
    let expected = tensor.checked_numel()?;
    if tensor.data_type == ONNX_DTYPE_FLOAT && tensor.float_data.len() != expected {
        bail!(
            "TensorProto '{}' truncated/malformed FLOAT payload: got {} floats, expected {} (dims {:?})",
            tensor.name,
            tensor.float_data.len(),
            expected,
            tensor.dims
        );
    }
    Ok(tensor)
}

/// Extract TensorProto from a Constant NodeProto if op_type == "Constant".
fn parse_constant_node(mut buf: &[u8]) -> Result<Option<(String, OnnxTensor)>> {
    let mut op_type = String::new();
    let mut first_output = String::new();
    let mut value_tensor: Option<OnnxTensor> = None;

    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf).context("NodeProto decode_key")?;
        match (tag, wire_type) {
            // field 2: repeated string output
            (2, WireType::LengthDelimited) => {
                let s = read_len_delimited(&mut buf)?;
                if first_output.is_empty() {
                    first_output = std::str::from_utf8(s).unwrap_or("").to_string();
                }
            }
            // field 4: string op_type
            (4, WireType::LengthDelimited) => {
                let s = read_len_delimited(&mut buf)?;
                op_type = std::str::from_utf8(s).unwrap_or("").to_string();
            }
            // field 5: repeated AttributeProto attribute
            (5, WireType::LengthDelimited) => {
                let attr_bytes = read_len_delimited(&mut buf)?;
                if let Some(t) = parse_value_attr(attr_bytes)? {
                    value_tensor = Some(t);
                }
            }
            _ => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                    .context("skip NodeProto field")?;
            }
        }
    }

    if op_type == "Constant" {
        if let Some(mut t) = value_tensor {
            if !first_output.is_empty() {
                t.name = first_output.clone();
                return Ok(Some((first_output, t)));
            }
        }
    }
    Ok(None)
}

/// Parse an AttributeProto and return its `t` (field 5: TensorProto) if `name` == "value".
fn parse_value_attr(mut buf: &[u8]) -> Result<Option<OnnxTensor>> {
    let mut attr_name = String::new();
    let mut tensor_bytes: Option<&[u8]> = None;
    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf).context("AttributeProto decode_key")?;
        match (tag, wire_type) {
            (1, WireType::LengthDelimited) => {
                let s = read_len_delimited(&mut buf)?;
                attr_name = std::str::from_utf8(s).unwrap_or("").to_string();
            }
            (5, WireType::LengthDelimited) => {
                tensor_bytes = Some(read_len_delimited(&mut buf)?);
            }
            _ => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                    .context("skip AttributeProto field")?;
            }
        }
    }
    if attr_name == "value" {
        if let Some(tb) = tensor_bytes {
            return Ok(Some(parse_tensor_proto(tb)?));
        }
    }
    Ok(None)
}

/// Extract the `name` field (field 8) from a raw TensorProto without decoding payloads.
fn peek_tensor_name(mut buf: &[u8]) -> Result<String> {
    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf)?;
        if tag == 8 && wire_type == WireType::LengthDelimited {
            let s = read_len_delimited(&mut buf)?;
            return Ok(std::str::from_utf8(s)?.to_string());
        }
        skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())?;
    }
    Ok(String::new())
}

/// Rewrite a single TensorProto's float payload in-place while preserving dims, data_type, name, and any unknown fields.
fn patch_tensor_proto_f32(orig: &[u8], new_values: &[f32]) -> Result<Vec<u8>> {
    // Validate dims and data_type first
    let parsed = parse_tensor_proto(orig)?;
    if parsed.data_type != ONNX_DTYPE_FLOAT {
        bail!(
            "Cannot patch TensorProto '{}': expected FLOAT (1), got data_type={}",
            parsed.name,
            parsed.data_type
        );
    }
    let expected = parsed.numel();
    if new_values.len() != expected {
        bail!(
            "Patch length mismatch for TensorProto '{}': got {} floats, expected {} (dims={:?})",
            parsed.name,
            new_values.len(),
            expected,
            parsed.dims
        );
    }

    let mut out = Vec::with_capacity(orig.len() + 16);
    let mut buf = orig;
    let mut wrote_raw_data = false;

    while !buf.is_empty() {
        let field_start = buf;
        let (tag, wire_type) = decode_key(&mut buf)?;
        match tag {
            // Drop old float_data (field 4) since we serialize cleanly into raw_data (field 9)
            4 => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())?;
            }
            // Replace raw_data (field 9) in-place
            9 => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())?;
                write_raw_data_field(&mut out, new_values);
                wrote_raw_data = true;
            }
            _ => {
                skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())?;
                let consumed = field_start.len() - buf.len();
                out.extend_from_slice(&field_start[..consumed]);
            }
        }
    }

    if !wrote_raw_data {
        write_raw_data_field(&mut out, new_values);
    }
    Ok(out)
}

fn write_raw_data_field(out: &mut Vec<u8>, values: &[f32]) {
    encode_key(9, WireType::LengthDelimited, out);
    encode_varint((values.len() * 4) as u64, out);
    out.reserve(values.len() * 4);
    for &v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// Read all initializers and Constant nodes from ONNX model bytes.
pub fn read_onnx_weights_from_bytes(model_bytes: &[u8]) -> Result<OnnxWeights> {
    let mut buf = model_bytes;
    let mut graph_slice: Option<&[u8]> = None;

    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf).context("ModelProto decode_key")?;
        if tag == 7 && wire_type == WireType::LengthDelimited {
            graph_slice = Some(read_len_delimited(&mut buf)?);
        } else {
            skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                .context("skip ModelProto field")?;
        }
    }

    let mut gbuf = graph_slice.context("ModelProto missing field 7 (graph)")?;
    let mut initializers = HashMap::new();
    let mut initializer_order = Vec::new();
    let mut constants = HashMap::new();
    let mut op_types = HashSet::new();
    let mut op_counts: HashMap<String, usize> = HashMap::new();
    let mut node_count = 0usize;

    while !gbuf.is_empty() {
        let (tag, wire_type) = decode_key(&mut gbuf).context("GraphProto decode_key")?;
        match (tag, wire_type) {
            // field 1: repeated NodeProto node
            (1, WireType::LengthDelimited) => {
                let nbytes = read_len_delimited(&mut gbuf)?;
                node_count += 1;
                if let Some(op) = peek_node_op_type(nbytes)? {
                    *op_counts.entry(op.clone()).or_insert(0) += 1;
                    op_types.insert(op);
                }
                if let Some((out_name, tensor)) = parse_constant_node(nbytes)? {
                    constants.insert(out_name, tensor);
                }
            }
            // field 5: repeated TensorProto initializer
            (5, WireType::LengthDelimited) => {
                let tbytes = read_len_delimited(&mut gbuf)?;
                let tensor = parse_tensor_proto(tbytes)?;
                initializer_order.push(tensor.name.clone());
                initializers.insert(tensor.name.clone(), tensor);
            }
            _ => {
                skip_field(wire_type, tag, &mut gbuf, prost::encoding::DecodeContext::default())
                    .context("skip GraphProto field")?;
            }
        }
    }

    Ok(OnnxWeights {
        initializers,
        initializer_order,
        constants,
        op_types,
        op_counts,
        node_count,
    })
}

pub fn read_onnx_weights(path: &Path) -> Result<OnnxWeights> {
    let bytes = fs::read(path).with_context(|| format!("failed to read ONNX file {}", path.display()))?;
    read_onnx_weights_from_bytes(&bytes)
}

/// Patch ONLY the specified float32 initializers in-place, preserving every other byte of the ONNX ModelProto.
/// If `patches` is empty, the output is bit-for-bit identical to `base_bytes`.
pub fn patch_onnx_initializers_bytes(
    base_bytes: &[u8],
    patches: &HashMap<String, Vec<f32>>,
) -> Result<Vec<u8>> {
    if patches.is_empty() {
        return Ok(base_bytes.to_vec());
    }

    let mut out = Vec::with_capacity(base_bytes.len());
    let mut buf = base_bytes;
    let mut matched = 0usize;

    while !buf.is_empty() {
        let field_start = buf;
        let (tag, wire_type) = decode_key(&mut buf).context("ModelProto patch decode_key")?;
        if tag == 7 && wire_type == WireType::LengthDelimited {
            let graph_bytes = read_len_delimited(&mut buf)?;
            let (new_graph, graph_matched) = patch_graph_proto(graph_bytes, patches)?;
            matched += graph_matched;
            encode_key(7, WireType::LengthDelimited, &mut out);
            encode_varint(new_graph.len() as u64, &mut out);
            out.extend_from_slice(&new_graph);
        } else {
            skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                .context("ModelProto patch skip")?;
            let consumed = field_start.len() - buf.len();
            out.extend_from_slice(&field_start[..consumed]);
        }
    }

    if matched != patches.len() {
        let existing = read_onnx_weights_from_bytes(base_bytes)?;
        let missing: Vec<&String> = patches
            .keys()
            .filter(|k| !existing.initializers.contains_key(*k))
            .collect();
        bail!(
            "Only patched {}/{} initializers; missing keys: {:?}",
            matched,
            patches.len(),
            missing
        );
    }

    Ok(out)
}

fn patch_graph_proto(
    graph_bytes: &[u8],
    patches: &HashMap<String, Vec<f32>>,
) -> Result<(Vec<u8>, usize)> {
    let mut out = Vec::with_capacity(graph_bytes.len());
    let mut buf = graph_bytes;
    let mut matched = 0usize;

    while !buf.is_empty() {
        let field_start = buf;
        let (tag, wire_type) = decode_key(&mut buf).context("GraphProto patch decode_key")?;
        if tag == 5 && wire_type == WireType::LengthDelimited {
            let tensor_bytes = read_len_delimited(&mut buf)?;
            let name = peek_tensor_name(tensor_bytes)?;
            if let Some(new_vals) = patches.get(&name) {
                let new_tensor = patch_tensor_proto_f32(tensor_bytes, new_vals)?;
                encode_key(5, WireType::LengthDelimited, &mut out);
                encode_varint(new_tensor.len() as u64, &mut out);
                out.extend_from_slice(&new_tensor);
                matched += 1;
            } else {
                let consumed = field_start.len() - buf.len();
                out.extend_from_slice(&field_start[..consumed]);
            }
        } else {
            skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
                .context("GraphProto patch skip")?;
            let consumed = field_start.len() - buf.len();
            out.extend_from_slice(&field_start[..consumed]);
        }
    }

    Ok((out, matched))
}

/// Required ONNX initializer names & shapes for a compatible Lite v2 ConvNeXt-Femto graph.
const REQUIRED_COMPAT_TENSORS: &[(&str, &[i64])] = &[
    ("backbone.stem.0.weight", &[48, 3, 4, 4]),
    ("backbone.stages.2.blocks.2.mlp.fc1.weight", &[768, 192, 1, 1]),
    ("backbone.stages.2.blocks.5.mlp.fc2.weight", &[192, 768, 1, 1]),
    ("backbone.stages.3.blocks.0.mlp.fc1.weight", &[1536, 384, 1, 1]),
    ("backbone.stages.3.blocks.1.mlp.fc2.weight", &[384, 1536, 1, 1]),
    ("onnx::MatMul_576", &[384, 192]),
    ("cls_proj.1.weight", &[192, 384]),
    ("onnx::MatMul_583", &[198, 12]),
    ("onnx::MatMul_590", &[192, 16]),
    ("sattn_head.mlp.1.weight", &[384, 1496]),
    ("sattn_head.mlp.4.weight", &[50, 384]),
    ("sattn_head.mlp.4.log_scale", &[50]),
    ("onnx::Add_603", &[1, 50]),
    ("onnx::Clip_598", &[50, 1]),
];

fn peek_node_op_type(mut buf: &[u8]) -> Result<Option<String>> {
    while !buf.is_empty() {
        let (tag, wire_type) = decode_key(&mut buf).context("NodeProto peek decode_key")?;
        if tag == 4 && wire_type == WireType::LengthDelimited {
            let bytes = read_len_delimited(&mut buf)?;
            return Ok(Some(String::from_utf8_lossy(bytes).into_owned()));
        }
        skip_field(wire_type, tag, &mut buf, prost::encoding::DecodeContext::default())
            .context("NodeProto peek skip")?;
    }
    Ok(None)
}

const REQUIRED_COMPAT_OPS: &[&str] = &["Conv", "MatMul", "Add", "Mul", "Div", "Clip", "Sigmoid"];

#[derive(Debug, Clone, serde::Serialize)]
pub struct BaseModelInfo {
    pub compatible: bool,
    pub is_personal_lora: bool,
    pub recorded_base_model_path: Option<String>,
    pub model_id: Option<String>,
    pub onnx_sha256: Option<String>,
}

/// Immutable in-memory snapshot of a validated base model (ONNX + sidecar JSON).
/// Loaded once per job so validation, training, and export never suffer disk TOCTOU.
#[derive(Debug, Clone)]
pub struct BaseModelSnapshot {
    info: BaseModelInfo,
    onnx_bytes: Vec<u8>,
    sidecar_raw: String,
    onnx_sha256: String,
    weights: OnnxWeights,
}

impl BaseModelSnapshot {
    pub fn info(&self) -> &BaseModelInfo { &self.info }
    pub fn onnx_sha256(&self) -> &str { &self.onnx_sha256 }
    pub(crate) fn onnx_bytes(&self) -> &[u8] { &self.onnx_bytes }
    pub(crate) fn sidecar_raw(&self) -> &str { &self.sidecar_raw }
    pub(crate) fn weights(&self) -> &OnnxWeights { &self.weights }
}

/// Load and validate `(base_onnx, base_json)` into a single cryptographically paired immutable snapshot.
pub fn load_compatible_base_snapshot(base_onnx: &Path, base_json: &Path) -> Result<BaseModelSnapshot> {
    if !base_onnx.is_file() {
        bail!("Base ONNX model not found: {}", base_onnx.display());
    }
    if !base_json.is_file() {
        bail!("Adjacent model manifest JSON not found: {}", base_json.display());
    }
    let sidecar_raw = fs::read_to_string(base_json)
        .with_context(|| format!("failed to read model manifest {}", base_json.display()))?;
    let meta: serde_json::Value =
        serde_json::from_str(&sidecar_raw).context("failed to parse model manifest JSON")?;
    if let Some(pl_val) = meta.get("personal_lora") {
        if !pl_val.is_object() {
            bail!("Incompatible model manifest: personal_lora metadata must be a JSON object.");
        }
    }
    let fonc = meta
        .get("fonc")
        .and_then(|f| f.as_object())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Incompatible model for personal fine-tuning: missing cosine-head manifest metadata (Lite v2 required)"
            )
        })?;
    if let Some(dim) = fonc.get("embedding_dim").and_then(|v| v.as_u64()) {
        if dim != 384 {
            bail!("Incompatible model for personal fine-tuning: expected embedding_dim=384, got {dim}");
        }
    }
    let r0_b64 = fonc
        .get("r0_anchor_f32_b64")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Incompatible model for personal fine-tuning: missing cosine-head manifest metadata (Lite v2 required)"
            )
        })?;
    let r0 = decode_f32_b64(r0_b64)?;
    if r0.len() != 384 || !r0.iter().all(|v| v.is_finite()) {
        bail!(
            "Incompatible model for personal fine-tuning: expected finite 384-d anchor, got len {}",
            r0.len()
        );
    }

    let onnx_bytes = fs::read(base_onnx)
        .with_context(|| format!("failed to read ONNX file {}", base_onnx.display()))?;
    let onnx_sha256 = sha256_hex(&onnx_bytes);
    // Enforce cryptographic pairing between sidecar JSON and ONNX weights when sidecar declares onnx_sha256.
    if let Some(expected_sha) = meta.get("onnx_sha256").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
        if !expected_sha.eq_ignore_ascii_case(&onnx_sha256) {
            bail!(
                "Model manifest onnx_sha256 does not match {} (mismatched ONNX/JSON pair).",
                base_onnx.display()
            );
        }
    }

    let weights = read_onnx_weights_from_bytes(&onnx_bytes)?;
    let conv_count = weights.op_counts.get("Conv").copied().unwrap_or(0);
    let matmul_count = weights.op_counts.get("MatMul").copied().unwrap_or(0);
    if weights.node_count < 120 || conv_count < 20 || matmul_count < 3 {
        bail!(
            "Incompatible model for personal fine-tuning: expected Lite v2 ConvNeXt graph (nodes={}, Conv={}, MatMul={})",
            weights.node_count,
            conv_count,
            matmul_count
        );
    }
    for &op in REQUIRED_COMPAT_OPS {
        if !weights.op_types.contains(op) {
            bail!(
                "Incompatible model for personal fine-tuning: expected Lite v2 ConvNeXt graph (missing operator '{}')",
                op
            );
        }
    }
    for &(name, expected_dims) in REQUIRED_COMPAT_TENSORS {
        let Some(t) = weights.initializers.get(name) else {
            bail!(
                "Incompatible model for personal fine-tuning: expected Lite v2 ConvNeXt graph (missing initializer '{}')",
                name
            );
        };
        if t.data_type != ONNX_DTYPE_FLOAT || t.dims.as_slice() != expected_dims {
            bail!(
                "Incompatible model for personal fine-tuning: unexpected layout for '{}' (dims {:?}, expected {:?})",
                name,
                t.dims,
                expected_dims
            );
        }
        let _ = t.as_f32()?;
    }
    // Validate finiteness across ALL FLOAT initializers and Constant nodes in the graph.
    for t in weights.initializers.values().chain(weights.constants.values()) {
        if t.data_type == ONNX_DTYPE_FLOAT {
            let _ = t.as_f32()?;
        }
    }

    let personal_obj = meta.get("personal_lora").and_then(|v| v.as_object());
    let is_personal_lora = personal_obj.is_some();
    let recorded_base_model_path = personal_obj
        .and_then(|p| p.get("base_model_path"))
        .and_then(|v| v.as_str())
        .map(String::from);

    let info = BaseModelInfo {
        compatible: true,
        is_personal_lora,
        recorded_base_model_path,
        model_id: meta.get("model_id").and_then(|v| v.as_str()).map(String::from),
        onnx_sha256: meta.get("onnx_sha256").and_then(|v| v.as_str()).map(String::from),
    };
    Ok(BaseModelSnapshot {
        info,
        onnx_bytes,
        sidecar_raw,
        onnx_sha256,
        weights,
    })
}

/// Validate that `(base_onnx, base_json)` is a compatible Lite v2 ConvNeXt-Femto model
/// with the exact 384-d cosine-head ONNX graph supported by personal LoRA patching.
pub fn validate_compatible_base_onnx(base_onnx: &Path, base_json: &Path) -> Result<BaseModelInfo> {
    Ok(load_compatible_base_snapshot(base_onnx, base_json)?.info)
}

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dst_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::rename(src, dst)
}

fn stage_temp_file(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let tmp_path: PathBuf = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{nanos}.{seq}",
        std::process::id()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("failed to write temporary file {}", tmp_path.display()));
    }
    Ok(tmp_path)
}

fn commit_staged_file(tmp_path: &Path, dst: &Path) -> Result<()> {
    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..6u32 {
        match atomic_replace_file(tmp_path, dst) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let transient = matches!(err.raw_os_error(), Some(5 | 32));
                if transient && attempt < 5 {
                    std::thread::sleep(Duration::from_millis(30 * (1u64 << attempt)));
                    continue;
                }
                last_err = Some(err);
                break;
            }
        }
    }
    let _ = fs::remove_file(tmp_path);
    if let Some(err) = last_err {
        return Err(err).with_context(|| format!("failed to commit file {}", dst.display()));
    }
    Ok(())
}

/// Write bytes atomically via a same-directory temporary file + atomic replace (no pre-delete).
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = stage_temp_file(path, bytes)?;
    commit_staged_file(&tmp, path)
}

/// Stage both ONNX and sidecar JSON completely on disk before committing either target.
pub fn write_model_pair_atomic(
    out_onnx: &Path,
    onnx_bytes: &[u8],
    out_json: &Path,
    json_bytes: &[u8],
) -> Result<()> {
    let tmp_onnx = stage_temp_file(out_onnx, onnx_bytes)?;
    let tmp_json = match stage_temp_file(out_json, json_bytes) {
        Ok(p) => p,
        Err(e) => {
            let _ = fs::remove_file(&tmp_onnx);
            return Err(e);
        }
    };
    let prev_json_backup = if out_json.is_file() {
        fs::read(out_json).ok()
    } else {
        None
    };
    if let Err(e) = commit_staged_file(&tmp_json, out_json) {
        let _ = fs::remove_file(&tmp_onnx);
        return Err(e);
    }
    if let Err(e) = commit_staged_file(&tmp_onnx, out_onnx) {
        if let Some(prev) = prev_json_backup {
            let _ = write_bytes_atomic(out_json, &prev);
        } else {
            let _ = fs::remove_file(out_json);
        }
        return Err(e);
    }
    Ok(())
}

pub fn patch_onnx_file(
    base_onnx: &Path,
    out_onnx: &Path,
    patches: &HashMap<String, Vec<f32>>,
) -> Result<String> {
    let base_bytes = fs::read(base_onnx)
        .with_context(|| format!("failed to read base ONNX {}", base_onnx.display()))?;
    let patched = patch_onnx_initializers_bytes(&base_bytes, patches)?;
    write_bytes_atomic(out_onnx, &patched)
        .with_context(|| format!("failed to write patched ONNX {}", out_onnx.display()))?;
    Ok(sha256_hex(&patched))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut s = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

pub fn encode_f32_b64(values: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(values.len() * 4);
    for &v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    BASE64.encode(&bytes)
}

pub fn decode_f32_b64(b64: &str) -> Result<Vec<f32>> {
    let raw = BASE64.decode(b64.trim().as_bytes()).context("base64 decode f32")?;
    if raw.len() % 4 != 0 {
        bail!("decoded f32 base64 byte length {} not divisible by 4", raw.len());
    }
    let mut out = Vec::with_capacity(raw.len() / 4);
    for chunk in raw.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    Ok(out)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PersonalLoraMeta {
    pub mode: String,
    pub base_model_path: String,
    pub base_onnx_sha256: String,
    pub created_at_utc: String,
    pub kept_epoch0: bool,
    pub best_epoch: usize,
    pub n_frames: usize,
    pub backend: String,
}

pub struct SidecarUpdate<'a> {
    pub onnx_sha256: &'a str,
    pub note: &'a str,
    pub r0_anchor: &'a [f32],
    pub r0_source: &'a str,
    pub w_unit: &'a [f32], // [50 * 384] row-major
    pub scale: &'a [f32],  // [50]
    pub bias: &'a [f32],   // [50]
    pub personal_lora: Option<&'a PersonalLoraMeta>,
}

pub fn build_updated_sidecar_bytes(
    base_sidecar_raw: &str,
    upd: &SidecarUpdate<'_>,
) -> Result<Vec<u8>> {
    if upd.r0_anchor.len() != 384 || !upd.r0_anchor.iter().all(|v| v.is_finite()) {
        bail!("Sidecar r0_anchor must be 384 finite floats");
    }
    if upd.w_unit.len() != 50 * 384 || !upd.w_unit.iter().all(|v| v.is_finite()) {
        bail!("Sidecar cosine_head w_unit must be 50x384 finite floats");
    }
    if upd.scale.len() != 50 || !upd.scale.iter().all(|v| v.is_finite()) {
        bail!("Sidecar cosine_head scale must be 50 finite floats");
    }
    if upd.bias.len() != 50 || !upd.bias.iter().all(|v| v.is_finite()) {
        bail!("Sidecar cosine_head bias must be 50 finite floats");
    }

    let mut root: serde_json::Value =
        serde_json::from_str(base_sidecar_raw).context("failed to parse base sidecar JSON")?;

    let r0_norm: f64 = upd
        .r0_anchor
        .iter()
        .map(|&v| (v as f64) * (v as f64))
        .sum::<f64>()
        .sqrt();
    let r0_norm_f32 = r0_norm as f32;
    if !r0_norm.is_finite() || !r0_norm_f32.is_finite() || r0_norm_f32 < 1e-6 {
        bail!("Sidecar r0_norm is non-finite or degenerate ({r0_norm})");
    }

    let obj = root
        .as_object_mut()
        .context("base sidecar JSON root is not an object")?;
    obj.insert("note".to_string(), serde_json::Value::String(upd.note.to_string()));
    obj.insert(
        "onnx_sha256".to_string(),
        serde_json::Value::String(upd.onnx_sha256.to_string()),
    );
    if let Some(pl) = upd.personal_lora {
        let orig_model_id = obj
            .get("model_id")
            .and_then(|v| v.as_str())
            .unwrap_or("mouth50-lite-v2")
            .to_string();
        let base_root_id = orig_model_id
            .split(":personal:")
            .next()
            .unwrap_or(&orig_model_id);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let uniq_seq = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let mut id_hasher = Sha256::new();
        id_hasher.update(upd.onnx_sha256.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(pl.mode.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(pl.created_at_utc.as_bytes());
        id_hasher.update(b"|");
        id_hasher.update(pl.n_frames.to_le_bytes());
        id_hasher.update(nanos.to_le_bytes());
        id_hasher.update(std::process::id().to_le_bytes());
        id_hasher.update(uniq_seq.to_le_bytes());
        for &v in upd.r0_anchor {
            id_hasher.update(v.to_le_bytes());
        }
        let digest = id_hasher.finalize();
        let mut short_tag = String::with_capacity(16);
        for b in &digest[..8] {
            use std::fmt::Write;
            let _ = write!(&mut short_tag, "{:02x}", b);
        }
        obj.insert(
            "model_id".to_string(),
            serde_json::Value::String(format!("{base_root_id}:personal:{short_tag}")),
        );
        let mut pl_val = serde_json::to_value(pl)?;
        if let Some(pl_obj) = pl_val.as_object_mut() {
            pl_obj.insert(
                "base_model_id".to_string(),
                serde_json::Value::String(base_root_id.to_string()),
            );
        }
        obj.insert("personal_lora".to_string(), pl_val);
    }

    let fonc = obj
        .get_mut("fonc")
        .and_then(|v| v.as_object_mut())
        .context("base sidecar JSON missing 'fonc' object")?;
    fonc.insert(
        "embedding_dim".to_string(),
        serde_json::Value::Number((upd.r0_anchor.len() as u64).into()),
    );
    fonc.insert(
        "r0_anchor_f32_b64".to_string(),
        serde_json::Value::String(encode_f32_b64(upd.r0_anchor)),
    );
    if fonc.contains_key("r0_anchor") {
        let arr: Vec<serde_json::Value> = upd
            .r0_anchor
            .iter()
            .map(|&v| serde_json::json!(v))
            .collect();
        fonc.insert("r0_anchor".to_string(), serde_json::Value::Array(arr));
    }
    fonc.insert("r0_norm".to_string(), serde_json::json!(r0_norm as f32));
    fonc.insert(
        "r0_source".to_string(),
        serde_json::Value::String(upd.r0_source.to_string()),
    );
    fonc.insert(
        "cosine_head".to_string(),
        serde_json::json!({
            "out_channels": 50,
            "in_features": upd.r0_anchor.len(),
            "w_unit_f32_b64": encode_f32_b64(upd.w_unit),
            "scale_f32_b64": encode_f32_b64(upd.scale),
            "bias_f32_b64": encode_f32_b64(upd.bias),
        }),
    );

    let formatted = serde_json::to_string_pretty(&root)?;
    Ok(formatted.into_bytes())
}

pub fn write_updated_sidecar(
    base_json: &Path,
    out_json: &Path,
    upd: &SidecarUpdate<'_>,
) -> Result<()> {
    let raw = fs::read_to_string(base_json)
        .with_context(|| format!("failed to read base sidecar {}", base_json.display()))?;
    let bytes = build_updated_sidecar_bytes(&raw, upd)?;
    write_bytes_atomic(out_json, &bytes)
        .with_context(|| format!("failed to write sidecar {}", out_json.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_corrupted_tensor_proto_rejected_without_panic() {
        // Negative dimension in TensorProto -> must return Err, never panic
        let mut neg_tensor = Vec::new();
        encode_key(1, WireType::Varint, &mut neg_tensor);
        encode_varint((-4i64) as u64, &mut neg_tensor);
        encode_key(2, WireType::Varint, &mut neg_tensor);
        encode_varint(ONNX_DTYPE_FLOAT as u64, &mut neg_tensor);
        assert!(parse_tensor_proto(&neg_tensor).is_err());

        // Truncated float raw_data (dims=[4], only 2 floats present) -> must return Err
        let mut trunc = Vec::new();
        encode_key(1, WireType::Varint, &mut trunc);
        encode_varint(4, &mut trunc);
        encode_key(2, WireType::Varint, &mut trunc);
        encode_varint(ONNX_DTYPE_FLOAT as u64, &mut trunc);
        write_raw_data_field(&mut trunc, &[1.0, 2.0]);
        assert!(parse_tensor_proto(&trunc).is_err());
    }

    #[test]
    fn test_sidecar_unique_id_without_timestamp_and_rejects_nan() {
        let base_json = serde_json::json!({
            "model_id": "lite-v2-base",
            "fonc": {
                "embedding_dim": 384,
                "r0_anchor_f32_b64": encode_f32_b64(&vec![1.0f32; 384])
            }
        })
        .to_string();
        let w_unit = vec![0.01f32; 50 * 384];
        let scale = vec![10.0f32; 50];
        let bias = vec![0.0f32; 50];
        let meta = PersonalLoraMeta {
            mode: "curated24".to_string(),
            base_model_path: "base.onnx".to_string(),
            base_onnx_sha256: "abc".to_string(),
            created_at_utc: String::new(),
            kept_epoch0: true,
            best_epoch: 0,
            n_frames: 100,
            backend: "cpu-flex".to_string(),
        };
        let b1 = build_updated_sidecar_bytes(
            &base_json,
            &SidecarUpdate {
                onnx_sha256: "same_sha",
                note: "n1",
                r0_anchor: &vec![1.0f32; 384],
                r0_source: "personal_user_rest_n10",
                w_unit: &w_unit,
                scale: &scale,
                bias: &bias,
                personal_lora: Some(&meta),
            },
        )
        .unwrap();
        let b2 = build_updated_sidecar_bytes(
            &base_json,
            &SidecarUpdate {
                onnx_sha256: "same_sha",
                note: "n2",
                r0_anchor: &vec![1.0f32; 384],
                r0_source: "personal_user_rest_n10",
                w_unit: &w_unit,
                scale: &scale,
                bias: &bias,
                personal_lora: Some(&meta),
            },
        )
        .unwrap();
        let v1: serde_json::Value = serde_json::from_slice(&b1).unwrap();
        let v2: serde_json::Value = serde_json::from_slice(&b2).unwrap();
        assert_ne!(v1["model_id"], v2["model_id"]);

        let mut nan_bias = bias.clone();
        nan_bias[0] = f32::NAN;
        assert!(build_updated_sidecar_bytes(
            &base_json,
            &SidecarUpdate {
                onnx_sha256: "same_sha",
                note: "n3",
                r0_anchor: &vec![1.0f32; 384],
                r0_source: "personal_user_rest_n10",
                w_unit: &w_unit,
                scale: &scale,
                bias: &nan_bias,
                personal_lora: Some(&meta),
            },
        )
        .is_err());
    }

    #[test]
    fn test_f32_base64_and_atomic_write_roundtrip() {
        let vals = vec![0.0f32, -1.25, 3.1415927, 42.0];
        let enc = encode_f32_b64(&vals);
        let dec = decode_f32_b64(&enc).unwrap();
        assert_eq!(vals, dec);

        let dir = std::env::temp_dir().join(format!(
            "picoet_lora_atomic_test_{}",
            std::process::id()
        ));
        let target = dir.join("nested").join("weights.bin");
        write_bytes_atomic(&target, b"first-payload").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first-payload");
        write_bytes_atomic(&target, b"second-payload-longer").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second-payload-longer");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_onnx_read_and_noop_roundtrip_bit_identical() {
        let Ok(base_str) = std::env::var("PICOET_LORA_TEST_ONNX") else {
            return;
        };
        let base_path = PathBuf::from(base_str);
        if !base_path.is_file() {
            return;
        }
        let orig_bytes = fs::read(&base_path).unwrap();
        let weights = read_onnx_weights_from_bytes(&orig_bytes).unwrap();
        assert!(
            weights.initializers.len() >= 150,
            "expected >=150 initializers, got {}",
            weights.initializers.len()
        );
        assert!(weights.node_count >= 300, "expected >=300 nodes, got {}", weights.node_count);

        // Compatibility validator accepts Lite v2
        let base_json = base_path.with_extension("json");
        if base_json.is_file() {
            let info = validate_compatible_base_onnx(&base_path, &base_json).unwrap();
            assert!(info.compatible);
        }

        // No-op patch must be bit-identical
        let empty = HashMap::new();
        let out_noop = patch_onnx_initializers_bytes(&orig_bytes, &empty).unwrap();
        assert_eq!(orig_bytes, out_noop);

        // Identity patch of one float initializer must roundtrip cleanly with exact values
        let first_f32 = weights
            .initializers
            .values()
            .find(|t| t.data_type == ONNX_DTYPE_FLOAT && !t.float_data.is_empty())
            .unwrap();
        let mut patches = HashMap::new();
        patches.insert(first_f32.name.clone(), first_f32.float_data.clone());
        let patched_bytes = patch_onnx_initializers_bytes(&orig_bytes, &patches).unwrap();
        let reparsed = read_onnx_weights_from_bytes(&patched_bytes).unwrap();
        assert_eq!(reparsed.initializers.len(), weights.initializers.len());
        assert_eq!(reparsed.node_count, weights.node_count);
        assert_eq!(
            reparsed.initializers[&first_f32.name].float_data,
            first_f32.float_data
        );
    }
}
