use super::{Status, Voice, download, engine};
use bzip2::read::BzDecoder;
use hanaloom_core::AppError;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, Read, Seek, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use tempfile::TempDir;
use tokio::sync::watch;
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};

pub(super) const INSTALLED: &str = "zh-en";
const STAGING: &str = ".install-";
pub(super) const TOTAL: u32 = RUNTIME.bytes + MODEL.bytes;

pub(super) struct Archive {
    pub tag: &'static str,
    pub name: &'static str,
    pub bytes: u32,
    sha: &'static str,
    folder: &'static str,
    files: &'static [(&'static str, &'static str)],
}

const RUNTIME: Archive = Archive {
    tag: "v2.0.4",
    name: "sherpa-onnx-v2.0.4-win-x64-shared-MT-Release-no-tts-lib",
    bytes: 8_477_986,
    sha: "cb82aa455d4058ab68b64ba0db79f35aabc407c93b679608116555ea1b6a18ae",
    folder: "lib",
    files: &[
        (
            "onnxruntime.dll",
            "7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25",
        ),
        (
            "onnxruntime_providers_shared.dll",
            "551d0e1fe4c227d8542314ba718d52f4379e0c7bfe729a37c59833a884e27b4d",
        ),
        (
            "sherpa-onnx-c-api.dll",
            "7040c4df0b2ef8aceed05e63e5ed97fc23377122b84a6b86798695f879dac57e",
        ),
    ],
};

const MODEL: Archive = Archive {
    tag: "asr-models",
    name: "sherpa-onnx-x-asr-480ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05",
    bytes: 133_895_136,
    sha: "fa5f63d618e5a01526e275a358bb7772e403f84808a4769fba52cffd8160bf74",
    folder: "",
    files: &[
        (
            "encoder.int8.onnx",
            "908596dcc137a73b95be908ca55e88caa1b3dbbe8027c171615f4b0609c5eb1e",
        ),
        (
            "decoder.onnx",
            "a1cbc9eac2d5e3fb6617a218c67ad6daaa7f4e0fd225f08b2c22ab0413c8c257",
        ),
        (
            "joiner.int8.onnx",
            "aedb7fa697b2ab43f20499826fff7c997eea7d67db77be97769aeeeb726e63b3",
        ),
        (
            "tokens.txt",
            "b818a60878b9aae978cbb8ad594acbd403d76d1af2e31ef4197c84e2dbdba27c",
        ),
    ],
};

pub(super) fn storage() -> AppError {
    AppError::new(
        "voice_storage",
        "无法写入或移除语音包，请检查磁盘空间和目录权限。",
    )
}

pub(super) fn integrity() -> AppError {
    AppError::new("voice_integrity", "语音包不完整或校验失败，请重新下载。")
}

fn ordinary(path: &Path) -> Result<bool, AppError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => Err(integrity()),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(storage()),
    }
}

fn verified(path: &Path, sha: &str) -> Result<File, AppError> {
    if !ordinary(path)? {
        return Err(integrity());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|_| integrity())?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|_| integrity())?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if digest != sha {
        return Err(integrity());
    }
    file.rewind().map_err(|_| integrity())?;
    Ok(file)
}

/// 保持文件的只读共享句柄到识别引擎释放，避免校验后被替换。
pub(super) fn lock_files(dir: &Path) -> Result<Vec<File>, AppError> {
    if !ordinary(dir)? {
        return Err(integrity());
    }
    RUNTIME
        .files
        .iter()
        .chain(MODEL.files)
        .map(|(name, sha)| verified(&dir.join(name), sha))
        .collect()
}

pub(super) fn inspect(root: &Path) -> Result<Status, AppError> {
    if !ordinary(root)? {
        return Ok(Status::Missing);
    }
    // 非正常退出可能留下临时目录，仅回收本功能创建的同级暂存目录。
    for entry in fs::read_dir(root).map_err(|_| storage())?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(STAGING)
            && matches!(ordinary(&entry.path()), Ok(true))
            && entry.path().is_dir()
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    let dir = root.join(INSTALLED);
    if !ordinary(&dir)? {
        return Ok(Status::Missing);
    }
    lock_files(&dir)?;
    Ok(Status::Ready)
}

pub(super) fn remove(root: &Path) -> Result<(), AppError> {
    let dir = root.join(INSTALLED);
    if ordinary(root)? && ordinary(&dir)? {
        fs::remove_dir_all(dir).map_err(|_| storage())?;
    }
    Ok(())
}

fn extract(
    archive: &Path,
    dest: &Path,
    spec: &Archive,
    cancel: &watch::Receiver<bool>,
) -> Result<(), AppError> {
    let file = verified(archive, spec.sha)?;
    let mut tar = tar::Archive::new(BzDecoder::new(BufReader::new(file)));
    let folder = Path::new(spec.name).join(spec.folder);
    let mut written = 0;
    for entry in tar.entries().map_err(|_| integrity())? {
        let mut entry = entry.map_err(|_| integrity())?;
        let path = entry.path().map_err(|_| integrity())?;
        let Some((name, _)) = spec
            .files
            .iter()
            .find(|(name, _)| path == folder.join(name))
        else {
            continue;
        };
        if !entry.header().entry_type().is_file() || entry.size() > 200 * 1024 * 1024 {
            return Err(integrity());
        }
        // 从固定名单构造目标名。压缩包中的路径、权限、链接和样例音频都不落盘。
        let mut output = File::create_new(dest.join(name)).map_err(|_| storage())?;
        let mut buffer = [0; 64 * 1024];
        loop {
            if *cancel.borrow() {
                return Err(storage());
            }
            let n = entry.read(&mut buffer).map_err(|_| integrity())?;
            if n == 0 {
                break;
            }
            output.write_all(&buffer[..n]).map_err(|_| storage())?;
        }
        written += 1;
    }
    if written != spec.files.len() {
        return Err(integrity());
    }
    Ok(())
}

fn unpack(stage: &Path, cancel: &watch::Receiver<bool>) -> Result<(), AppError> {
    let dir = stage.join(INSTALLED);
    fs::create_dir(&dir).map_err(|_| storage())?;
    for spec in [&RUNTIME, &MODEL] {
        let file = stage.join(spec.name);
        extract(&file, &dir, spec, cancel)?;
        fs::remove_file(file).map_err(|_| storage())?;
    }
    // 实际创建一次本地识别流，兼容性或依赖错误在设置中报告，全程不打开麦克风。
    engine::Recognizer::open(&dir)?;
    Ok(())
}

pub(super) async fn prepare(
    voice: &Voice,
    app: &tauri::AppHandle,
    mut cancel: watch::Receiver<bool>,
) -> Result<TempDir, AppError> {
    let root = voice.root.clone();
    let stage = tauri::async_runtime::spawn_blocking(move || {
        if !ordinary(&root)? {
            fs::create_dir(&root).map_err(|_| storage())?;
        }
        tempfile::Builder::new()
            .prefix(STAGING)
            .tempdir_in(&root)
            .map_err(|_| storage())
    })
    .await
    .map_err(|_| storage())??;
    let client = download::client()?;
    for spec in [&RUNTIME, &MODEL] {
        let dest = stage.path().join(spec.name);
        tokio::select! {
            biased;
            _ = cancel.changed() => return Err(storage()),
            result = download::archive(&client, &dest, spec, |bytes| {
                let mut state = voice.lock();
                if state.view.status == Status::Downloading {
                    state.view.received += bytes;
                    state.publish(app, Status::Downloading, None);
                }
            }) => result?,
        }
    }
    {
        let mut state = voice.lock();
        if *cancel.borrow() {
            return Err(storage());
        }
        state.publish(app, Status::Installing, None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        unpack(stage.path(), &cancel)?;
        Ok(stage)
    })
    .await
    .map_err(|_| storage())?
}

pub(super) fn activate(root: &Path, stage: TempDir) -> Result<(), AppError> {
    remove(root)?;
    fs::rename(stage.path().join(INSTALLED), root.join(INSTALLED)).map_err(|_| storage())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "从官方 GitHub 分段下载语音包，需联网"]
    async fn download_official_pack() {
        let client = download::client().unwrap();
        let stage = tempfile::tempdir().unwrap();
        let mut received = 0;
        for spec in [&RUNTIME, &MODEL] {
            let dest = stage.path().join(spec.name);
            download::archive(&client, &dest, spec, |n| {
                received += n;
                assert!(received <= TOTAL);
            })
            .await
            .unwrap();
            verified(&dest, spec.sha).unwrap();
        }
        assert_eq!(received, TOTAL);
        println!("官方压缩包校验通过，进度 {received}/{TOTAL}");
    }

    #[test]
    fn absent_partial_corrupt_and_removed_packs_never_become_ready() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("voice");
        assert!(matches!(inspect(&root), Ok(Status::Missing)));
        assert!(!root.exists());
        fs::create_dir_all(root.join(".install-interrupted")).unwrap();
        fs::write(root.join("keep"), "outside").unwrap();
        assert!(matches!(inspect(&root), Ok(Status::Missing)));
        assert!(!root.join(".install-interrupted").exists());
        let dir = root.join(INSTALLED);
        fs::create_dir(&dir).unwrap();
        assert!(inspect(&root).is_err());
        for (name, _) in RUNTIME.files.iter().chain(MODEL.files) {
            fs::write(dir.join(name), "modified").unwrap();
        }
        assert!(inspect(&root).is_err());
        remove(&root).unwrap();
        assert!(matches!(inspect(&root), Ok(Status::Missing)));
        assert_eq!(fs::read(root.join("keep")).unwrap(), b"outside");
    }

    #[test]
    fn hash_verification_rejects_a_modified_archive() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("sample");
        fs::write(&path, b"abc").unwrap();
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let lock = verified(&path, sha).unwrap();
        assert!(fs::write(&path, b"xyz").is_err());
        drop(lock);
        fs::write(&path, b"xyz").unwrap();
        assert!(verified(&path, sha).is_err());
    }

    #[test]
    #[ignore = "使用本机下载的两个官方语音包压缩文件进行离线验收"]
    fn real_archive_install_cancel_remove_and_reinstall() {
        let source = std::path::PathBuf::from(std::env::var_os("HANALOOM_VOICE_ARCHIVES").unwrap());
        let root = tempfile::tempdir().unwrap();
        for cancelled in [true, false, false] {
            let stage = tempfile::tempdir_in(root.path()).unwrap();
            let (_tx, rx) = watch::channel(cancelled);
            for spec in [&RUNTIME, &MODEL] {
                fs::copy(
                    source.join(format!("{}.tar.bz2", spec.name)),
                    stage.path().join(spec.name),
                )
                .unwrap();
            }
            if cancelled {
                assert!(unpack(stage.path(), &rx).is_err());
            } else {
                unpack(stage.path(), &rx).unwrap();
                activate(root.path(), stage).unwrap();
                assert!(matches!(inspect(root.path()), Ok(Status::Ready)));
                remove(root.path()).unwrap();
            }
            assert!(matches!(inspect(root.path()), Ok(Status::Missing)));
        }
    }
}
