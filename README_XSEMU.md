# Tequila for XSEmu

Add **https://github.com/QuickdrawGuy/teqxsemu** as an XSEmu custom runner.
Select the runner and launch: it opens **Tequila's original desktop launcher**
with XSEmu's selected game directory. Use Tequila's Play button and native settings.

Based on upstream Tequila **0.5.0**, commit
`5ec53af67f166917ccd16bb06745c76b878afcf6`. All original engine, shader,
desktop UI, hardware preset, runtime installer and updater sources are unchanged.
See [the original documentation](README.md) for supported hardware and setup.

## Build and install

XSEmu uses its normal locked MSVC build:

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir target -p victory --bin victory
```

The adapter invokes the **original `scripts/build-release.ps1 -SkipInstaller`**.
It builds the original frontend, engine and launcher, with the original release
flags, checks matching build IDs, and packages all generated shader assets and
variants. It embeds that source-built portable package in `victory.exe`, because
XSEmu installs only one executable. No prebuilt engine or launcher is downloaded.

Requirements: Windows x64, upstream's pinned Rust toolchain, MSVC C++ build tools
and a Windows SDK containing DXC (or `DXC` set to `dxc.exe`). The build downloads
checksum-pinned official Node 22.24.0 and pnpm 10.12.4 into an isolated build
directory; it makes no global Node/pnpm installation. Internet access and several
GB of free build space are needed. Keep the checkout clean, as upstream's release
script requires. The first build compiles both native applications and takes time.

On first launch, the original portable files are installed into **`tequila/` beside
XSEmu's installed `victory.exe`**. Tequila's Runtimes tab remains responsible for
its normal runtime dependencies; they are not bundled by this adapter. The build
preserves upstream shader sidecars and the separate NVIDIA/raw shader variants.

## Settings and behavior

Tequila chooses its usual profile: a portable marker/config beside its launcher,
then `F:/UserData/tequila-launcher` if that console-style directory exists,
otherwise the Windows roaming profile **`%APPDATA%/app.tequila.launcher`**.
Its config remains **`launcher-config.json`** in that profile. Native cache/save
locations, custom paths and automatic hardware presets remain native settings.

The adapter updates only `paths.gameDir` in an existing config. For a new profile,
it supplies `LARP_GAME_DIR` to the child process and lets Tequila create all its
own defaults. XSEmu's generic console/config fields do not override native options.
Choose console, RT, texture quality and other settings in Tequila's launcher.
No XSEmu pre-cache command is advertised: use the original launcher's preparation
controls, and its native `prepare-shaders` CLI when needed.

No arguments opens the original GUI. Other native CLI commands (`--version`,
`--help`, `translate`, `prepare-shaders`, etc.) pass through to `tequila.exe`.
XSEmu's exact `run <exe> --execute --console <model>` handshake opens the GUI.
Stopping XSEmu's runner terminates the launcher and its child processes through
a Windows Job Object. Native in-app updates remain functional; repeated launches
of the same runner do not overwrite a self-updated engine/launcher. Installing
a newly built runner intentionally installs its own bundled Tequila version.

## Preservation checks

`python xsemu/verify-preservation.py` verifies every original file against its
upstream Git blob (allowing only declared CRLF checkout rules for native command
scripts) and every original locked dependency resolution. The root lockfile has only
additions for the adapter (plus dependency-name disambiguation). The nested
launcher lockfile is unchanged. `victory-formats` re-exports `larp-formats` without
copying or replacing its codecs. Its `bcpack-tables.bin` is a documented importer
marker, never read as data; it prevents XSEmu fetching an unrelated legacy table.

The Windows workflow uses XSEmu's exact build command, checks preservation,
runs adapter/process-lifetime and original format tests, verifies the packaged
native CLI/assets/build IDs, and opens the original desktop window with an
isolated test profile. These are build and startup checks, not a substitute for
actual gameplay testing on supported hardware. GPL-3.0-or-later and original
attribution remain intact.
