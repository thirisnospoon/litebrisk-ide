# Puts ty and ruff (the wheels for this system from PyPI) into vendor\tools and debugpy into
# vendor\debugpy-lib: `cargo xtask fetch` (xtask/src/fetch.rs has the versions).
# Usage (from the repository root): powershell -ExecutionPolicy Bypass -File scripts\fetch-debugpy.ps1
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
cargo xtask fetch
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
