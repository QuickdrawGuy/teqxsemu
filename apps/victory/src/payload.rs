use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(windows)]
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/payload.rs"));
}

#[cfg(windows)]
pub fn install(root: &Path) -> Result<()> {
    install_archive(root, bundled::ARCHIVE, bundled::SHA256)
}

fn ordinary(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            ensure!(
                !info.file_type().is_symlink(),
                "refusing a linked payload path: {}",
                path.display()
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    info.file_attributes() & 0x400 == 0,
                    "refusing a reparse payload path: {}",
                    path.display()
                );
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

static SERIAL: AtomicU64 = AtomicU64::new(0);
fn unique(parent: &Path, suffix: &str) -> PathBuf {
    parent.join(format!(
        ".teqxsemu-{}-{}-{suffix}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    ordinary(path)?;
    let parent = path.parent().context("file has no parent")?;
    let temp = unique(parent, "write.part");
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            };
            let from: Vec<_> = temp.as_os_str().encode_wide().chain(Some(0)).collect();
            let to: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            ensure!(
                unsafe {
                    MoveFileExW(
                        from.as_ptr(),
                        to.as_ptr(),
                        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                    )
                } != 0,
                "cannot replace {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            );
        }
        #[cfg(not(windows))]
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg_attr(not(windows), allow(dead_code))]
fn install_archive(root: &Path, archive: &[u8], expected: &str) -> Result<()> {
    ensure!(
        format!("{:x}", Sha256::digest(archive)) == expected,
        "embedded native package checksum mismatch"
    );
    let lock_path = root.join(".teqxsemu-install.lock");
    ordinary(&lock_path)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    lock.lock()
        .context("cannot lock Tequila payload installation")?;
    let native = root.join("tequila");
    ordinary(&native)?;
    let marker = root.join(".teqxsemu-payload.sha256");
    ordinary(&marker)?;
    // Leave a native self-update in place on subsequent runs. Reinstallation
    // happens only for a new runner bundle, or a missing native executable.
    if fs::read_to_string(&marker)
        .ok()
        .is_some_and(|v| v.trim() == expected)
        && native.join("tequila.exe").is_file()
        && native.join("tequila-launcher.exe").is_file()
    {
        return Ok(());
    }
    let stage = unique(root, "payload.part");
    fs::create_dir(&stage)?;
    let result = (|| -> Result<()> {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
        let mut files = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let relative = entry
                .name()
                .strip_prefix("tequila-win64/")
                .context("unexpected native package root")?;
            if relative.is_empty() {
                continue;
            }
            ensure!(!relative.contains('\\'), "invalid native package separator");
            let path = Path::new(relative);
            ensure!(
                path.components().all(|c| matches!(c, Component::Normal(_)))
                    && !relative.contains(':')
                    && !relative
                        .split('/')
                        .any(|s| s.ends_with('.') || s.ends_with(' ')),
                "unsafe native package path"
            );
            ensure!(
                entry
                    .unix_mode()
                    .is_none_or(|mode| mode & 0o170000 != 0o120000),
                "linked native package entry"
            );
            if entry.is_dir() {
                continue;
            }
            ensure!(
                seen.insert(relative.to_lowercase()),
                "duplicate native package entry"
            );
            let relative = path.to_path_buf();
            let staged = stage.join(&relative);
            fs::create_dir_all(staged.parent().unwrap())?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged)?;
            std::io::copy(&mut entry, &mut output)?;
            files.push(relative);
        }
        ensure!(
            seen.contains("tequila.exe")
                && seen.contains("tequila-launcher.exe")
                && seen
                    .iter()
                    .any(|p| p.starts_with("shader-replace/") && p.ends_with(".dxil")),
            "native package is missing its engine, launcher or compiled shaders"
        );
        fs::create_dir_all(&native)?;
        // Only upstream-packaged files are replaced. User runtimes, saves,
        // portable markers, config, mods and caches are never removed.
        for relative in files {
            let dest = native.join(&relative);
            let mut parent = native.clone();
            for part in relative.parent().unwrap().components() {
                parent.push(part.as_os_str());
                ordinary(&parent)?;
                fs::create_dir_all(&parent)?;
            }
            atomic_write(&dest, &fs::read(stage.join(relative))?)?;
        }
        atomic_write(&marker, expected.as_bytes())
    })();
    let _ = fs::remove_dir_all(stage);
    result
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub struct Temp(pub PathBuf);
    impl Temp {
        pub fn new() -> Self {
            let dir = unique(&std::env::temp_dir(), "test é");
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn archive(extra: Option<&str>) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in [
            "tequila.exe",
            "tequila-launcher.exe",
            "shader-replace/synthetic.compute.dxil",
            "shader-replace/raw/synthetic.compute.dxil",
        ]
        .into_iter()
        .chain(extra)
        {
            zip.start_file(
                format!("tequila-win64/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"source-built test fixture").unwrap();
        }
        zip.finish().unwrap().into_inner()
    }
    #[test]
    fn installs_full_package_and_preserves_native_updates_and_user_files() {
        let tmp = Temp::new();
        let data = archive(None);
        let hash = format!("{:x}", Sha256::digest(&data));
        install_archive(&tmp.0, &data, &hash).unwrap();
        let native = tmp.0.join("tequila");
        assert!(
            native
                .join("shader-replace/raw/synthetic.compute.dxil")
                .is_file()
        );
        fs::write(native.join("tequila.exe"), b"native updater's newer engine").unwrap();
        fs::write(
            native.join("tequila-launcher.exe"),
            b"native updater's newer launcher",
        )
        .unwrap();
        fs::write(native.join("launcher-config.json"), b"user config").unwrap();
        fs::create_dir_all(native.join("dlss")).unwrap();
        fs::write(native.join("dlss/user.dll"), b"user runtime").unwrap();
        install_archive(&tmp.0, &data, &hash).unwrap();
        assert_eq!(
            fs::read(native.join("tequila.exe")).unwrap(),
            b"native updater's newer engine"
        );
        assert_eq!(
            fs::read(native.join("tequila-launcher.exe")).unwrap(),
            b"native updater's newer launcher"
        );
        fs::remove_file(native.join("tequila.exe")).unwrap();
        install_archive(&tmp.0, &data, &hash).unwrap();
        assert_eq!(
            fs::read(native.join("launcher-config.json")).unwrap(),
            b"user config"
        );
        assert_eq!(
            fs::read(native.join("dlss/user.dll")).unwrap(),
            b"user runtime"
        );
    }
    #[test]
    fn rejects_bad_checksum_and_archive_traversal_before_installing() {
        let tmp = Temp::new();
        let data = archive(None);
        assert!(install_archive(&tmp.0, &data, "wrong").is_err());
        for name in [
            "../escape",
            "shader-replace/../../escape",
            "C:/escape",
            "dir\\escape",
            "TEQUILA.EXE",
        ] {
            let data = archive(Some(name));
            let hash = format!("{:x}", Sha256::digest(&data));
            assert!(install_archive(&tmp.0, &data, &hash).is_err(), "{name}");
            assert!(!tmp.0.join("tequila/tequila.exe").exists());
        }
    }
    #[test]
    fn a_new_bundle_does_not_delete_saves_or_runtime_files() {
        let tmp = Temp::new();
        let data = archive(None);
        install_archive(&tmp.0, &data, &format!("{:x}", Sha256::digest(&data))).unwrap();
        let native = tmp.0.join("tequila");
        fs::create_dir_all(native.join("data")).unwrap();
        fs::write(native.join("data/save"), b"save").unwrap();
        let newer = archive(Some("README.md"));
        install_archive(&tmp.0, &newer, &format!("{:x}", Sha256::digest(&newer))).unwrap();
        assert_eq!(fs::read(native.join("data/save")).unwrap(), b"save");
        assert!(native.join("README.md").is_file());
    }
}
