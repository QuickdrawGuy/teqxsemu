use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq)]
pub enum Request {
    Launcher(Option<OsString>),
    Native,
}

/// Intercept only XSEmu's exact run handshake. All other arguments belong to
/// Tequila. XSEmu's console selector must not override the native UI's profile.
pub fn request(args: &[OsString]) -> Result<Request> {
    if args.is_empty() {
        return Ok(Request::Launcher(None));
    }
    if args.first().is_none_or(|a| a != "run") {
        return Ok(Request::Native);
    }
    if args.len() != 5 {
        return Ok(Request::Native);
    }
    let valid = (args[2] == "--execute" && args[3] == "--console")
        || (args[2] == "--console" && args[4] == "--execute");
    if !valid {
        return Ok(Request::Native);
    }
    let console = if args[2] == "--execute" {
        &args[4]
    } else {
        &args[3]
    };
    ensure!(
        console == "series-s" || console == "series-x",
        "invalid XSEmu console model"
    );
    Ok(Request::Launcher(Some(args[1].clone())))
}

pub fn game_directory(exe: &Path) -> Result<PathBuf> {
    let exe =
        dunce::canonicalize(exe).with_context(|| format!("cannot locate {}", exe.display()))?;
    ensure!(exe.is_file(), "the selected game executable is not a file");
    // Same executable requirement as the original launcher's config.rs.
    ensure!(
        exe.file_name().is_some_and(|n| n
            .to_string_lossy()
            .eq_ignore_ascii_case("game_scarlett_master.exe")),
        "Tequila's native launcher requires game_scarlett_master.exe"
    );
    Ok(exe
        .parent()
        .context("game executable has no directory")?
        .to_path_buf())
}

pub fn profile_base(native: &Path, user_data: &Path, roaming: &Path) -> PathBuf {
    if [
        "tequila-portable.txt",
        "vodka-portable.txt",
        "launcher-config.json",
    ]
    .iter()
    .any(|n| native.join(n).is_file())
    {
        native.to_path_buf()
    } else if user_data.is_dir() {
        user_data.join("tequila-launcher")
    } else {
        roaming.join("app.tequila.launcher")
    }
}

#[cfg(windows)]
pub fn profile_directory(native: &Path) -> Result<PathBuf> {
    use std::{os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath},
    };
    // Match Tauri/dirs' Known Folder lookup, including redirected profiles.
    let mut raw = null_mut();
    let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, 0, null_mut(), &mut raw) };
    ensure!(
        hr >= 0 && !raw.is_null(),
        "cannot resolve Tequila's native roaming profile (HRESULT {hr:#x})"
    );
    let mut len = 0;
    unsafe {
        while *raw.add(len) != 0 {
            len += 1;
        }
    }
    let roaming = PathBuf::from(OsString::from_wide(unsafe {
        std::slice::from_raw_parts(raw, len)
    }));
    unsafe {
        CoTaskMemFree(raw.cast());
    }
    Ok(profile_base(native, Path::new("F:/UserData"), &roaming))
}

/// Preserve launch options, presets, saves, caches, and unknown future keys.
/// On a fresh profile the launcher itself creates the complete config.
pub fn select_game(base: &Path, game: &Path) -> Result<()> {
    let file = base.join("launcher-config.json");
    let bytes = match fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", file.display())),
    };
    let mut config: serde_json::Value = serde_json::from_slice(&bytes)
        .context("Tequila's existing config is invalid; it has been left unchanged")?;
    let object = config
        .as_object_mut()
        .context("Tequila's config must be a JSON object")?;
    let paths = object
        .entry("paths")
        .or_insert_with(|| serde_json::json!({}));
    let paths = paths
        .as_object_mut()
        .context("Tequila's paths must be a JSON object")?;
    let selected = serde_json::Value::String(
        game.to_str()
            .context("game path is not valid Unicode")?
            .to_owned(),
    );
    if paths.get("gameDir") == Some(&selected) {
        return Ok(());
    }
    paths.insert("gameDir".into(), selected);
    let mut updated = serde_json::to_vec_pretty(&config)?;
    updated.push(b'\n');
    super::payload::atomic_write(&file, &updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::payload::tests::Temp;
    #[test]
    fn intercepts_only_the_launcher_contract() {
        let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(request(&[]).unwrap(), Request::Launcher(None));
        for a in [
            args(&[
                "run",
                "C:/game/game_scarlett_master.exe",
                "--execute",
                "--console",
                "series-s",
            ]),
            args(&[
                "run",
                "C:/game/game_scarlett_master.exe",
                "--console",
                "series-x",
                "--execute",
            ]),
        ] {
            assert!(matches!(request(&a).unwrap(), Request::Launcher(Some(_))));
        }
        for a in [
            args(&["--version"]),
            args(&["run", "native.exe"]),
            args(&["translate", "--pipelines", "game"]),
            args(&[
                "run",
                "game",
                "--execute",
                "--console",
                "series-s",
                "--help",
            ]),
        ] {
            assert_eq!(request(&a).unwrap(), Request::Native);
        }
    }
    #[test]
    fn changes_only_game_dir_and_retains_unknown_keys_and_types() {
        let tmp = Temp::new();
        let file = tmp.0.join("launcher-config.json");
        let before = serde_json::json!({"paths":{"gameDir":"old", "larpExe":"custom engine.exe", "cacheDir":"my cache", "dataDir":"my saves"},
            "launch":{"console":"series-x", "rt":"on", "streamBudget":1536, "mipBias":-0.5, "unknown":[true,4]}, "theme":{"accent":"pink"}, "future":"retained"});
        fs::write(&file, serde_json::to_vec(&before).unwrap()).unwrap();
        select_game(&tmp.0, Path::new("new game é")).unwrap();
        let mut after: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(after["paths"]["gameDir"], "new game é");
        after["paths"]["gameDir"] = before["paths"]["gameDir"].clone();
        assert_eq!(after, before);
    }
    #[test]
    fn fresh_and_invalid_profiles_are_not_overwritten() {
        let tmp = Temp::new();
        let file = tmp.0.join("launcher-config.json");
        select_game(&tmp.0, Path::new("game")).unwrap();
        assert!(!file.exists());
        for bad in [b"broken".as_slice(), b"[]", b"{\"paths\":false}"] {
            fs::write(&file, bad).unwrap();
            assert!(select_game(&tmp.0, Path::new("game")).is_err());
            assert_eq!(fs::read(&file).unwrap(), bad);
        }
    }
    #[test]
    fn native_profile_precedence_matches_portable_console_and_roaming() {
        let tmp = Temp::new();
        let native = tmp.0.join("native");
        let user = tmp.0.join("UserData");
        let roaming = tmp.0.join("roaming");
        fs::create_dir_all(&native).unwrap();
        assert_eq!(
            profile_base(&native, &user, &roaming),
            roaming.join("app.tequila.launcher")
        );
        fs::create_dir(&user).unwrap();
        assert_eq!(
            profile_base(&native, &user, &roaming),
            user.join("tequila-launcher")
        );
        fs::create_dir(native.join("tequila-portable.txt")).unwrap();
        assert_eq!(
            profile_base(&native, &user, &roaming),
            user.join("tequila-launcher")
        );
        fs::remove_dir(native.join("tequila-portable.txt")).unwrap();
        for marker in [
            "tequila-portable.txt",
            "vodka-portable.txt",
            "launcher-config.json",
        ] {
            fs::write(native.join(marker), b"").unwrap();
            assert_eq!(profile_base(&native, &user, &roaming), native);
            fs::remove_file(native.join(marker)).unwrap();
        }
    }
}
