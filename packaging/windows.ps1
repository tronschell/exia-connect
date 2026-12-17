$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
$previousZip = $env:EXIA_SETUP_ZIP
try {
    $payload = Join-Path (Get-Location) "target/setup-files"
    New-Item -ItemType Directory -Force -Path "dist", $payload | Out-Null
    $files = "$payload/Exia Connect.exe"
    cargo build --locked --release
    if ($LASTEXITCODE -ne 0) { throw "Windows app build failed" }
    Copy-Item "target/release/exia-connect.exe" "$payload/Exia Connect.exe"
    $env:EXIA_SETUP_ZIP = Join-Path (Get-Location) "target/setup.zip"
    Compress-Archive -Path $files -DestinationPath $env:EXIA_SETUP_ZIP -Force
    cargo build --locked --release --features setup
    if ($LASTEXITCODE -ne 0) { throw "Windows setup build failed" }
    Copy-Item "target/release/exia-connect.exe" "dist/Install Exia Connect.exe"
    Compress-Archive -Path "dist/Install Exia Connect.exe" -DestinationPath "dist/Exia-Connect-Windows-x64.zip" -Force
} finally {
    $env:EXIA_SETUP_ZIP = $previousZip
    Pop-Location
}
