[CmdletBinding()]
param([Parameter(Mandatory)][string]$TargetDir)
$ErrorActionPreference = 'Stop'
$repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
$tools = Join-Path $TargetDir 'build-tools'
$nodeVersion = '22.24.0'
$nodeHash = '4263b6f719b291ceec663d4416100e745429f3981e76eb97d362409e635e3366'
$pnpmVersion = '10.12.4'
$nodeRoot = Join-Path $tools "node-v$nodeVersion-win-x64"
$node = Join-Path $nodeRoot 'node.exe'
New-Item -ItemType Directory -Force -Path $tools | Out-Null
if (-not (Test-Path -LiteralPath $node -PathType Leaf)) {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $archive = Join-Path $tools 'node.zip.part'
    try {
        Invoke-WebRequest -UseBasicParsing -Uri "https://nodejs.org/dist/v$nodeVersion/node-v$nodeVersion-win-x64.zip" -OutFile $archive
        if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -cne $nodeHash) {
            throw 'Official Node build-tool archive SHA-256 mismatch.'
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($archive, $tools)
    } finally {
        Remove-Item -LiteralPath $archive -Force -ErrorAction SilentlyContinue
    }
}
if ((& $node --version).Trim() -cne "v$nodeVersion") { throw 'Unexpected Node build-tool version.' }
$env:PATH = "$nodeRoot;$env:PATH"
$pnpmPrefix = Join-Path $tools "pnpm-$pnpmVersion"
$pnpmBin = Join-Path $pnpmPrefix 'node_modules\.bin'
$pnpm = Join-Path $pnpmBin 'pnpm.cmd'
if (-not (Test-Path -LiteralPath $pnpm -PathType Leaf)) {
    & $node (Join-Path $nodeRoot 'node_modules\npm\bin\npm-cli.js') install --prefix $pnpmPrefix "pnpm@$pnpmVersion" --ignore-scripts --no-audit --no-fund --package-lock=false
    if ($LASTEXITCODE -ne 0) { throw 'Could not install the isolated pnpm build tool.' }
}
$env:PATH = "$pnpmBin;$env:PATH"
if ((& $pnpm --version).Trim() -cne $pnpmVersion) { throw 'Unexpected pnpm build-tool version.' }
# Upstream's workspace YAML selects a source-local store, ahead of environment
# config. Pass only the store location as a CLI option, keeping generated cache
# files outside the clean source checkout required by the release script.
$teqNode = $node
$teqPnpmEntry = Join-Path $pnpmPrefix 'node_modules\pnpm\bin\pnpm.cjs'
$teqPnpmStore = Join-Path $tools 'pnpm-store'
function pnpm.cmd { & $teqNode $teqPnpmEntry "--config.store-dir=$teqPnpmStore" @args }
# Original script chooses the exact engine flags, frontend frozen lockfile,
# launcher build, matching build IDs, shader variants, licenses and ZIP layout.
& (Join-Path $repo 'scripts\build-release.ps1') -TargetDir $TargetDir -SkipInstaller
if ($LASTEXITCODE -ne 0) { throw "Original Tequila build failed with exit code $LASTEXITCODE." }
