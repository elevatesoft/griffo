param([ValidateRange(1, 24)] [int] $Jobs = 2)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    & (Join-Path $PSScriptRoot 'build-windows.ps1') -Jobs $Jobs
    $metadata = & cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo.toml' }
    $version = ($metadata.packages | Where-Object name -eq 'griffo').version
    $exe = Join-Path $metadata.target_directory 'x86_64-pc-windows-msvc\windows-release\griffo.exe'
    $shown = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
    if ($shown -ne $version) { throw "The app says version '$shown', but Cargo.toml says '$version'" }

    $dist = Join-Path $metadata.target_directory 'dist'
    $name = "Griffo-$version-windows-x64"
    $stage = Join-Path $dist $name
    $archive = Join-Path $dist "$name.zip"
    Remove-Item -LiteralPath $stage, $archive -Recurse -Force -ErrorAction SilentlyContinue
    $null = New-Item -ItemType Directory -Path $stage
    Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'Griffo.exe')
    Copy-Item -LiteralPath 'LICENSE' -Destination (Join-Path $stage 'LICENSE.txt')
    Copy-Item -LiteralPath 'windows/Register-OpenWith.ps1' -Destination $stage
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $archive
    Remove-Item -LiteralPath $stage -Recurse -Force

    "Size: $((Get-Item -LiteralPath $archive).Length) bytes"
    "SHA-256: $((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant())"
    $archive
} finally {
    Pop-Location
}
