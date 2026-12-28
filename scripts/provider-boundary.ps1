# Run in a fresh process so only the semantic library gets this policy.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$work = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid()))
$env:CLIPPY_CONF_DIR = $work.FullName
Copy-Item (Join-Path $PSScriptRoot 'provider-clippy.toml') (Join-Path $work 'clippy.toml')
function Test-ProviderSnippet([string] $Body, [bool] $Forbidden) {
    $path = Join-Path $work 'provider.rs'
    Set-Content -LiteralPath $path -Value $Body -Encoding utf8NoBOM
    $out = & clippy-driver --edition=2024 --crate-type=lib --emit=metadata --out-dir $work -Dclippy::disallowed_methods $path 2>&1
    $exit = $LASTEXITCODE
    if ($Forbidden) {
        if ($exit -eq 0 -or ($out -join "\n") -notmatch 'disallowed method') {
            throw "Boundary did not reject $Body for the expected reason. $out"
        }
    } elseif ($exit -ne 0) { throw "Legal in-memory read rejected. $out" }
}

Test-ProviderSnippet 'pub fn source(text: &str) -> usize { text.len() }' $false
Test-ProviderSnippet 'use std::fs::read as load; pub fn bypass() { let _ = load("ignored"); }' $true
Test-ProviderSnippet 'use std::fs as f; pub fn scan() { let _ = f::read_dir("."); }' $true
Test-ProviderSnippet 'pub fn open(path: &std::path::Path) { let _ = path.metadata(); }' $true
Test-ProviderSnippet 'pub fn build() { let _ = std::process::Command::new("ignored"); }' $true
cargo clippy --locked --offline --lib --all-features -j1 -- -D warnings -D clippy::disallowed_methods
exit $LASTEXITCODE
