param(
    [Parameter(Mandatory=$true)][string]$Directory,
    [switch]$SourceOnly,
    [switch]$Reference
)
$ErrorActionPreference = 'Stop'
$commit = '3237c1496bb7566637d2bacf51c67d8c984d4e56'
if (Test-Path -LiteralPath $Directory) { throw 'Choose a new directory.' }
New-Item -ItemType Directory -Path $Directory | Out-Null
Push-Location -LiteralPath $Directory
try {
    git init -q upstream
    if ($LASTEXITCODE) { throw 'git init failed' }
    git -C upstream fetch --depth=1 https://github.com/anthropics/rattle.git $commit
    if ($LASTEXITCODE) { throw 'git fetch failed' }
    git -C upstream update-ref HEAD $commit
    if ($LASTEXITCODE) { throw 'git update-ref failed' }
    python -B "$PSScriptRoot/port.py" upstream tree
    if ($LASTEXITCODE) { throw 'source preparation failed' }
    if ($SourceOnly) { return }
    $env:CARGO_TARGET_DIR = Join-Path $PWD 'out'
    $env:CARGO_HOME = Join-Path $PWD 'cargo-home'
    $env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS='12'
    $env:CARGO_PROFILE_RELEASE_LTO='off'
    $env:RUSTFLAGS='-C link-arg=-Wl,--stack,33554432'
    $env:CC_x86_64_pc_windows_gnu=(Get-Command gcc.exe).Source
    $env:AR_x86_64_pc_windows_gnu=(Get-Command ar.exe).Source
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=$env:CC_x86_64_pc_windows_gnu
    $env:Path=(Split-Path $env:CC_x86_64_pc_windows_gnu)+';'+$env:Path
    Push-Location tree/antt
    try {
        cargo build --release --locked --target x86_64-pc-windows-gnu -p antt -p antt-core -j 6
        if ($LASTEXITCODE) { throw 'AnTT build failed' }
    } finally { Pop-Location }
    $bin = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-gnu/release'
    python -B "$PSScriptRoot/bench.py" "$bin/antt.exe" tree bench
    if ($LASTEXITCODE) { throw 'AnTT benchmark failed' }
    python -B "$PSScriptRoot/check_core.py" "$bin/antt-core.exe" tree corpus
    if ($LASTEXITCODE) { throw 'AnTT core benchmark failed' }
    python -B "$PSScriptRoot/verify_corpus.py" "$bin/antt.exe" tree corpus/core.csv corpus/recheck.json
    if ($LASTEXITCODE) { throw 'AnTT core cross-check failed' }
    if ($Reference) {
        New-Item -ItemType Directory first | Out-Null
        Copy-Item "$bin/antt.exe","$bin/antt-core.exe" -Destination first
        python -B "$PSScriptRoot/room.py" tree
        if ($LASTEXITCODE) { throw 'second adapter preparation failed' }
        Push-Location tree/antt
        try {
            cargo build --release --locked --target x86_64-pc-windows-gnu -p antt -j 6
            if ($LASTEXITCODE) { throw 'second AnTT build failed' }
        } finally { Pop-Location }
        python -B "$PSScriptRoot/reference.py" "$bin/antt.exe" tree second_run
        if ($LASTEXITCODE) { throw 'inspect the reference front end diagnostics' }
    }
} finally { Pop-Location }
