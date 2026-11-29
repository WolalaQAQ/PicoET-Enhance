use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

#[derive(Deserialize)]
struct Manifest {
    model_id: String,
    base_url: String,
    files: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    bytes: u64,
    sha256: String,
}

pub fn file_hash(path: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    io::copy(
        &mut fs::File::open(path).map_err(|e| e.to_string())?,
        &mut hash,
    )
    .map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_size_is_not_a_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.json");
        fs::write(&path, b"abc").unwrap();
        let asset = Asset {
            name: "fixture.json".into(),
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        };
        verify(&path, &asset).unwrap();
        fs::write(&path, b"abd").unwrap();
        assert!(verify(&path, &asset).is_err());
    }

    #[test]
    fn release_mirror_installs_complete_verified_directory() {
        let Ok(mirror) = std::env::var("PICOET_TEST_RELEASE_MIRROR") else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let installed = download(tmp.path(), &mirror).unwrap();
        let path = Path::new(&installed);
        let sidecar =
            serde_json::from_slice(&fs::read(path.with_extension("json")).unwrap()).unwrap();
        assert!(is_release_pair(path, &sidecar).unwrap());
        assert!(path.with_file_name("LICENSE-DINOV3.md").is_file());
        assert_eq!(download(tmp.path(), &mirror).unwrap(), installed);
    }
}

fn verify(path: &Path, asset: &Asset) -> Result<(), String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() != asset.bytes
        || file_hash(path)? != asset.sha256
    {
        return Err(format!("Checksum mismatch: {}", asset.name));
    }
    Ok(())
}

fn manifest() -> Manifest {
    serde_json::from_str(include_str!("../default-model.json"))
        .expect("invalid bundled model catalog")
}

pub fn is_release_pair(path: &Path, sidecar: &serde_json::Value) -> Result<bool, String> {
    let manifest = manifest();
    if sidecar["model_id"].as_str() != Some(&manifest.model_id)
        || sidecar["candidate_only"] != false
    {
        return Ok(false);
    }
    for asset in manifest.files {
        match asset.name.rsplit('.').next() {
            Some("onnx") => verify(path, &asset)?,
            Some("json") => verify(&path.with_extension("json"), &asset)?,
            _ => (),
        }
    }
    Ok(true)
}

pub fn download(root: &Path, mirror: &str) -> Result<String, String> {
    let manifest = manifest();
    let base = if mirror.is_empty() {
        &manifest.base_url
    } else {
        mirror.trim_end_matches('/')
    };
    let models = root.join("models");
    let dest = models.join("v24a-fp16");
    if !dest.exists() {
        fs::create_dir_all(&models).map_err(|e| e.to_string())?;
        let stage = tempfile::tempdir_in(&models).map_err(|e| e.to_string())?;
        let client = reqwest::blocking::Client::new();
        for asset in &manifest.files {
            let path = stage.path().join(&asset.name);
            let mut response = client
                .get(format!("{base}/{}", asset.name))
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|e| e.to_string())?;
            response
                .copy_to(&mut fs::File::create(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            verify(&path, asset)?;
        }
        if let Err(e) = fs::rename(stage.path(), &dest) {
            if !dest.is_dir() {
                return Err(e.to_string());
            }
        }
    }
    for asset in &manifest.files {
        verify(&dest.join(&asset.name), asset)?;
    }
    Ok(dest
        .join("vft_student_50_fp16.onnx")
        .to_string_lossy()
        .into_owned())
}
