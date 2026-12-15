[CmdletBinding()]
param([switch] $SkipTests)
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
$previous = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
try {
    if (!$SkipTests) {
        & cargo test --locked
        if ($LASTEXITCODE) { throw 'Tests failed' }
    }
    # Apply only to the Windows executable, never to host proc macros.
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
    & cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir target
    if ($LASTEXITCODE) { throw 'Release build failed' }
    New-Item -ItemType Directory -Path dist -Force | Out-Null
    Copy-Item target/x86_64-pc-windows-msvc/release/YuoClipRust.exe dist/YuoClipRust.exe -Force
    Get-FileHash dist/YuoClipRust.exe -Algorithm SHA256 | Format-List
} finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $previous
    Pop-Location
}
