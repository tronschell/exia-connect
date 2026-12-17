$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
$previousZip = $env:EXIA_SETUP_ZIP
$previousFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
try {
    # Include the Visual C++ runtime in both programs. Build tools run on the host.
    $target = "x86_64-pc-windows-msvc"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$previousFlags -C target-feature=+crt-static".Trim()
    $payload = Join-Path (Get-Location) "target/setup-files"
    New-Item -ItemType Directory -Force -Path "dist", $payload | Out-Null
    $files = @("$payload/Exia Connect.exe", "LICENSE", "licenses/LGPL-2.1.txt", "licenses/NOTICES.md")
    cargo build --locked --release --target $target
    if ($LASTEXITCODE -ne 0) { throw "Windows app build failed" }
    Copy-Item "target/$target/release/exia-connect.exe" "$payload/Exia Connect.exe"
    $env:EXIA_SETUP_ZIP = Join-Path (Get-Location) "target/setup.zip"
    # Package only the reviewed program and notices. Never include a player build.
    Compress-Archive -LiteralPath $files -DestinationPath $env:EXIA_SETUP_ZIP -Force
    cargo build --locked --release --target $target --features setup
    if ($LASTEXITCODE -ne 0) { throw "Windows setup build failed" }
    Copy-Item "target/$target/release/exia-connect.exe" "dist/Exia-Connect-Windows-x64.exe"
} finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousFlags
    $env:EXIA_SETUP_ZIP = $previousZip
    Pop-Location
}
