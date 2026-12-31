param([switch] $DebugBuild, [ValidateRange(1, 24)] [int] $Jobs = 2)

$ErrorActionPreference = 'Stop'
$target = 'x86_64-pc-windows-msvc'
$root = Split-Path -Parent $PSScriptRoot
$previous = $env:GRIFFO_WINDOWS_NOTICES
Push-Location $root
try {
    $buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    if (-not [IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $root $buildRoot }
    $archive = Join-Path $buildRoot 'windows-notices.zip'
    & py.exe -3 scripts/prepare-windows-notices.py $target $archive
    if ($LASTEXITCODE -ne 0) { throw 'Windows license generation failed' }
    $env:GRIFFO_WINDOWS_NOTICES = $archive
    $cargoArgs = @('build', '--locked', '--jobs', "$Jobs", '--target', $target)
    if (-not $DebugBuild) { $cargoArgs += @('--profile', 'windows-release') }
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) { throw 'Windows build failed' }
    if (-not $DebugBuild) {
        $exe = Get-Item -LiteralPath (Join-Path $buildRoot "$target\windows-release\griffo.exe")
        if ($exe.Length -gt 8MB) { throw "Windows executable is $($exe.Length) bytes; limit is 8 MiB" }
        "Windows executable: $($exe.Length) bytes"
    }
} finally {
    $env:GRIFFO_WINDOWS_NOTICES = $previous
    Pop-Location
}
