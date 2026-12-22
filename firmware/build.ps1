# Builds the firmware and writes firmware\out\fancy2wled-atoms3-<version>.bin, ready for the setup page's update, and
# ...-install.bin for a first install over USB (tools\package_firmware.py).
# Needs: Visual Studio Build Tools, Python, `espup install --targets esp32s3 --std`, ldproxy and espflash (docs/rust-port/PLAN.md).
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
    Set-Location ..
    # the update image and the first-install one (DIO header: what the installed bootloader expects)
    python tools\package_firmware.py
    if ($LASTEXITCODE -ne 0) { throw 'could not make the release files' }
    $version = (Select-String -Path firmware\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
    cargo run -q -p fwb-core --example check_image --locked -- "firmware\out\fancy2wled-atoms3-$version.bin"
    if ($LASTEXITCODE -ne 0) { throw 'the image would be refused' }
}
finally {
    Pop-Location
}
