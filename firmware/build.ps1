# Builds the firmware and writes firmware\out\fancy2wled-atoms3-<version>.bin, ready for the setup page's update.
# Needs: Visual Studio Build Tools, `espup install --targets esp32s3 --std`, ldproxy and espflash (docs/rust-port/PLAN.md).
#   powershell -ExecutionPolicy Bypass -File firmware\build.ps1
$ErrorActionPreference = 'Stop'
# ESP-IDF cannot build below a long path or one with spaces
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = 'C:\fwb-target' }
. (Join-Path $env:USERPROFILE 'export-esp.ps1')
$env:Path = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' + $env:Path
Push-Location $PSScriptRoot
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    New-Item -ItemType Directory -Force out | Out-Null
    $image = Join-Path $PSScriptRoot "out\fancy2wled-atoms3-$version.bin"
    # DIO, 80 MHz, 8 MB: what the installed bootloader expects, read from the application's header
    espflash save-image --chip esp32s3 --flash-mode dio --flash-freq 80mhz --flash-size 8mb `
        (Join-Path $env:CARGO_TARGET_DIR 'xtensa-esp32s3-espidf\release\fwb-firmware') $image
    if ($LASTEXITCODE -ne 0) { throw 'could not make the image' }
    Set-Location ..
    cargo run -q -p fwb-core --example check_image --locked -- $image
    if ($LASTEXITCODE -ne 0) { throw 'the image would be refused' }
}
finally {
    Pop-Location
}
