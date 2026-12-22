# Build from a PowerShell session with the Rust MSVC toolchain.
# Keep local source locations out of Rust diagnostics embedded in release binaries.
$ErrorActionPreference = 'Stop'
$previous = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    $flags = @()
    if ($previous) {
        $flags += $previous
    } elseif ($env:RUSTFLAGS) {
        $flags += $env:RUSTFLAGS -split '\s+'
    }
    $flags += "--remap-path-prefix=$env:USERPROFILE=/build/home"
    if ($env:CARGO_HOME) {
        $flags += "--remap-path-prefix=$env:CARGO_HOME=/build/cargo"
    }
    $flags += "--remap-path-prefix=$($PWD.Path)=/build/oneup"
    $flags += '-Clink-arg=/PDBALTPATH:%_PDB%'
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $pnpm = if (Get-Command pnpm.cmd -ErrorAction SilentlyContinue) { 'pnpm.cmd' } else { 'pnpm' }
    & $pnpm --dir ui tauri build --bundles nsis
    if ($LASTEXITCODE -ne 0) {
        throw "Tauri build failed with exit code $LASTEXITCODE"
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previous
    Pop-Location
}
