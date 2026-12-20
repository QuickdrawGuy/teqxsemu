//! XSEmu's entry point. The engine and desktop UI remain upstream Tequila.
use anyhow::{Context, Result};

#[cfg(windows)]
fn run() -> Result<u32> {
    use std::{ffi::OsString, path::Path};
    use victory::{bridge, job, payload};
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let request = bridge::request(&args)?;
    let this = dunce::canonicalize(std::env::current_exe()?)?;
    let root = this.parent().context("runner directory is missing")?;
    payload::install(root)?;
    let native = root.join("tequila");
    match request {
        bridge::Request::Launcher(game) => {
            let base = bridge::profile_directory(&native)?;
            let mut environment = Vec::new();
            if let Some(game) = game {
                let game_dir = bridge::game_directory(Path::new(&game))?;
                bridge::select_game(&base, &game_dir)?;
                // With a new profile, let Config::initial choose all native
                // defaults. Never create a partial launcher-config.json.
                environment.push((OsString::from("LARP_GAME_DIR"), game_dir.into_os_string()));
            }
            job::run(
                &native.join("tequila-launcher.exe"),
                &[],
                &native,
                &environment,
            )
        }
        bridge::Request::Native => {
            let cwd = std::env::current_dir()?;
            job::run(&native.join("tequila.exe"), &args, &cwd, &[])
        }
    }
}

#[cfg(not(windows))]
fn run() -> Result<u32> {
    anyhow::bail!("Tequila's XSEmu runner requires 64-bit Windows with MSVC and DirectX 12")
}

fn main() {
    match run().context("teqxsemu") {
        Ok(code) => std::process::exit(code as i32),
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
    }
}
