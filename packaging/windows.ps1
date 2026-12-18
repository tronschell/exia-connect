$ErrorActionPreference = "Stop"
Push-Location (Join-Path $PSScriptRoot "..")
$previousFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
try {
    # Include the Visual C++ runtime. Build tools run on the host.
    $target = "x86_64-pc-windows-msvc"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$previousFlags -C target-feature=+crt-static".Trim()
    New-Item -ItemType Directory -Force -Path "dist" | Out-Null
    # One program: run from anywhere it installs itself, run from its install folder it is Connect.
    cargo build --locked --release --target $target
    if ($LASTEXITCODE -ne 0) { throw "Windows build failed" }
    Copy-Item "target/$target/release/exia-connect.exe" "dist/Exia-Connect-Windows-x64.exe"
} finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previousFlags
    Pop-Location
}
