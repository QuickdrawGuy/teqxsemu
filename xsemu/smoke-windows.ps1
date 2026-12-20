[CmdletBinding()]
param([Parameter(Mandatory)][string]$Runner)
$ErrorActionPreference = 'Stop'
# Rust canonicalizes the selected executable. CI's TEMP may use an 8.3 user
# directory, so compare the directories Windows resolves, not their spelling.
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
public static class TeqSmokePath {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern IntPtr CreateFileW(string path, uint access, uint share, IntPtr security, uint creation, uint flags, IntPtr template);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern uint GetFinalPathNameByHandleW(IntPtr file, StringBuilder path, uint size, uint flags);
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr file);
    public static string Resolve(string path) {
        IntPtr file = CreateFileW(path, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero);
        if (file == new IntPtr(-1)) throw new Win32Exception(Marshal.GetLastWin32Error(), "Cannot resolve directory: " + path);
        try {
            var buffer = new StringBuilder(32768);
            uint size = GetFinalPathNameByHandleW(file, buffer, (uint)buffer.Capacity, 0);
            if (size == 0 || size >= buffer.Capacity) throw new Win32Exception(Marshal.GetLastWin32Error());
            return buffer.ToString().TrimEnd('\\');
        } finally { CloseHandle(file); }
    }
}
'@
$Runner = (Resolve-Path -LiteralPath $Runner).Path
$root = Split-Path $Runner
$native = Join-Path $root 'tequila'
$temp = Join-Path $env:TEMP ('teqxsemu-smoke-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $temp | Out-Null
$process = $null
try {
    $stdout = Join-Path $temp 'version.txt'
    $stderr = Join-Path $temp 'error.txt'
    $process = Start-Process -FilePath $Runner -ArgumentList '--version' -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    if (-not $process.WaitForExit(120000)) { throw 'Native --version did not finish.' }
    $process.Refresh()
    if ($process.ExitCode -ne 0) { throw "Native --version failed: $(Get-Content -LiteralPath $stderr -Raw)" }
    $text = Get-Content -LiteralPath $stdout -Raw
    if ($text -notmatch 'tequila 0\.5\.0') { throw "Unexpected native version: $text" }
    foreach ($name in @('tequila.exe', 'tequila-launcher.exe', 'LICENSE', 'ATTRIBUTION.md', 'scripts/get-runtimes.ps1')) {
        if (-not (Test-Path -LiteralPath (Join-Path $native $name) -PathType Leaf)) { throw "Missing native file: $name" }
    }
    $ids = @()
    foreach ($name in @('tequila.exe', 'tequila-launcher.exe')) {
        $bytes = [IO.File]::ReadAllBytes((Join-Path $native $name))
        if ($bytes[0] -ne 0x4d -or $bytes[1] -ne 0x5a) { throw "Not a Windows executable: $name" }
        $found = @([regex]::Matches([Text.Encoding]::GetEncoding(28591).GetString($bytes), 'TEQUILA-BUILD-ID:([0-9a-f]{12}-[0-9]{14});') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
        if ($found.Count -ne 1) { throw "Missing/ambiguous original build ID: $name" }
        $ids += $found[0]
    }
    if ($ids[0] -cne $ids[1]) { throw 'Engine/launcher builds do not match.' }
    $shaders = @(Get-ChildItem -LiteralPath (Join-Path $native 'shader-replace') -Recurse -File -Filter '*.dxil')
    if ($shaders.Count -lt 1) { throw 'Compiled native shader assets are missing.' }
    if (-not (Test-Path -LiteralPath (Join-Path $native 'shader-replace/nvidia-od') -PathType Container)) { throw 'Original NVIDIA shader variant is missing.' }
    Write-Host "PASS: native CLI, matching source-built engine/launcher ($($ids[0])), $($shaders.Count) compiled shader assets."

    # Use a native portable profile so CI never touches a real roaming profile.
    # The fixture exercises opening the original UI, not executing game code.
    Set-Content -LiteralPath (Join-Path $native 'tequila-portable.txt') -Value '' -Encoding UTF8
    $game = Join-Path $temp 'selected game'
    New-Item -ItemType Directory -Path $game | Out-Null
    $exe = Join-Path $game 'game_scarlett_master.exe'
    [IO.File]::WriteAllBytes($exe, [byte[]](0x4d, 0x5a, 0, 0))
    $configPath = Join-Path $native 'launcher-config.json'
    $config = @{
        paths = @{ gameDir = 'old selection'; larpExe = (Join-Path $native 'tequila.exe'); dataDir = (Join-Path $temp 'saves'); cacheDir = (Join-Path $temp 'cache'); bindings = ''; shaderReplace = (Join-Path $native 'shader-replace') }
        launch = @{ console = 'series-x'; rt = 'hardware'; cpuProfile = 'custom'; texturePolicy = 'vram'; prewarmReviewed = $true; workersReviewed = $true; weatherFixReviewed = $true }
        theme = @{}
    }
    [IO.File]::WriteAllText($configPath, ($config | ConvertTo-Json -Depth 10), [Text.UTF8Encoding]::new($false))
    $arguments = 'run "' + $exe + '" --execute --console series-s'
    $process = Start-Process -FilePath $Runner -ArgumentList $arguments -PassThru -RedirectStandardOutput (Join-Path $temp 'gui-out.txt') -RedirectStandardError (Join-Path $temp 'gui-error.txt')
    $deadline = [DateTime]::UtcNow.AddSeconds(90)
    $gui = $null
    while ([DateTime]::UtcNow -lt $deadline) {
        $process.Refresh()
        if ($process.HasExited) { throw "Adapter exited before the native UI opened: $(Get-Content -LiteralPath (Join-Path $temp 'gui-error.txt') -Raw)" }
        $gui = Get-Process -Name 'tequila-launcher' -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowTitle -eq 'TEQUILA' } | Select-Object -First 1
        if ($gui) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $gui) { throw 'Original TEQUILA desktop window did not open.' }
    Start-Sleep -Seconds 3
    $gui.Refresh()
    if ($gui.HasExited) { throw 'Native launcher exited immediately after startup.' }
    $actual = Get-Content -LiteralPath $configPath -Raw | ConvertFrom-Json
    $actualGame = [TeqSmokePath]::Resolve($actual.paths.gameDir)
    $expectedGame = [TeqSmokePath]::Resolve($game)
    Write-Host "Native gameDir: $($actual.paths.gameDir); selected: $game"
    if (-not [String]::Equals($actualGame, $expectedGame, [StringComparison]::OrdinalIgnoreCase)) {
        throw "XSEmu game selection mismatch: '$actualGame' != '$expectedGame'."
    }
    if ($actual.launch.console -cne 'series-x' -or $actual.launch.rt -cne 'hardware' -or $actual.launch.texturePolicy -cne 'vram') { throw 'Adapter changed native launch options.' }
    if ($actual.paths.dataDir -cne (Join-Path $temp 'saves')) { throw 'Adapter changed the native save location.' }
    $guiId = $gui.Id
    Stop-Process -Id $process.Id -Force
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while ((Get-Process -Id $guiId -ErrorAction SilentlyContinue) -and [DateTime]::UtcNow -lt $deadline) { Start-Sleep -Milliseconds 200 }
    if (Get-Process -Id $guiId -ErrorAction SilentlyContinue) { throw 'Stopping the runner left the native launcher running.' }
    Write-Host 'PASS: XSEmu handshake opened the original TEQUILA window, retained native settings/saves, and stopped its process tree.'
    Write-Host 'Actual gameplay, graphics and FPS require a local game and supported GPU; this test makes no gameplay claim.'
} finally {
    if ($process -and -not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
}
