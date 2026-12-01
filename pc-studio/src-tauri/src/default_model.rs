use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

#[derive(Deserialize)]
struct Manifest {
    model_id: String,
    base_url: String,
    #[serde(default)]
    fallback_urls: Vec<String>,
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
    fn download_falls_back_to_next_base_when_primary_fails() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = b"abc";
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(body);
            }
        });

        let dead = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let files = vec![Asset {
            name: "fixture.json".into(),
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
        }];
        let tmp = tempfile::tempdir().unwrap();
        let bases = vec![format!("http://{dead_addr}"), format!("http://{addr}")];
        let stage = download_into_stage(tmp.path(), &files, &bases).unwrap();
        verify(&stage.path().join("fixture.json"), &files[0]).unwrap();
        server.join().unwrap();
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

pub fn default_model_id() -> String {
    manifest().model_id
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

fn candidate_bases(manifest: &Manifest, mirror: &str) -> Vec<String> {
    let trimmed = mirror.trim().trim_end_matches('/');
    if !trimmed.is_empty() {
        return vec![trimmed.to_string()];
    }
    let mut bases = vec![manifest.base_url.trim_end_matches('/').to_string()];
    for url in &manifest.fallback_urls {
        let u = url.trim().trim_end_matches('/');
        if !u.is_empty() && !bases.iter().any(|b| b == u) {
            bases.push(u.to_string());
        }
    }
    bases
}

fn download_into_stage(
    models: &Path,
    files: &[Asset],
    bases: &[String],
) -> Result<tempfile::TempDir, String> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| e.to_string())?;
    let mut last_err = String::from("No download URL configured");
    for base in bases {
        let stage = tempfile::tempdir_in(models).map_err(|e| e.to_string())?;
        let mut ok = true;
        for asset in files {
            let path = stage.path().join(&asset.name);
            let fetched = client
                .get(format!("{base}/{}", asset.name))
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|e| e.to_string())
                .and_then(|mut response| {
                    let mut out = fs::File::create(&path).map_err(|e| e.to_string())?;
                    response.copy_to(&mut out).map_err(|e| e.to_string())?;
                    verify(&path, asset)
                });
            if let Err(err) = fetched {
                last_err = err;
                ok = false;
                break;
            }
        }
        if ok {
            return Ok(stage);
        }
    }
    Err(last_err)
}

pub fn download(root: &Path, mirror: &str) -> Result<String, String> {
    let manifest = manifest();
    let bases = candidate_bases(&manifest, mirror);
    let models = root.join("models");
    let dest = models.join("mouth50-lite-v2");
    let dest_valid = dest.is_dir()
        && manifest
            .files
            .iter()
            .all(|asset| verify(&dest.join(&asset.name), asset).is_ok());
    if !dest_valid {
        fs::create_dir_all(&models).map_err(|e| e.to_string())?;
        let stage = download_into_stage(&models, &manifest.files, &bases)?;
        let stage_path = stage.keep();
        let mut last_err = None;
        for attempt in 0..6u32 {
            if dest.exists() {
                let rm_res = if dest.is_dir() {
                    fs::remove_dir_all(&dest)
                } else {
                    fs::remove_file(&dest)
                };
                if let Err(err) = rm_res {
                    let transient = matches!(err.raw_os_error(), Some(5 | 32));
                    if transient && attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(50 * (1u64 << attempt)));
                        continue;
                    }
                    last_err = Some(err);
                    break;
                }
            }
            match fs::rename(&stage_path, &dest) {
                Ok(()) => {
                    last_err = None;
                    break;
                }
                Err(err) => {
                    let transient = matches!(err.raw_os_error(), Some(5 | 32));
                    if transient && attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(50 * (1u64 << attempt)));
                        continue;
                    }
                    last_err = Some(err);
                    break;
                }
            }
        }
        if let Some(e) = last_err {
            let _ = fs::remove_dir_all(&stage_path);
            let raced_valid = dest.is_dir()
                && manifest
                    .files
                    .iter()
                    .all(|asset| verify(&dest.join(&asset.name), asset).is_ok());
            if !raced_valid {
                return Err(e.to_string());
            }
        }
    }
    for asset in &manifest.files {
        verify(&dest.join(&asset.name), asset)?;
    }
    let onnx_name = manifest
        .files
        .iter()
        .find(|a| a.name.ends_with(".onnx"))
        .map(|a| a.name.as_str())
        .ok_or("Default model manifest missing .onnx entry")?;
    Ok(dest.join(onnx_name).to_string_lossy().into_owned())
}
