<#
.SYNOPSIS
  Compila o navegador Vela para Windows: dist\windows-x64\vela.exe

.DESCRIPTION
  Gera em dist\windows-x64\:
    vela.exe          O NAVEGADOR (motor + nucleo Rust + janela), um arquivo so
    vela-tool.exe     ferramenta de desenvolvimento (sites, Shield, auditoria)
    vela_core.h       API C do nucleo
  e, com -Pulsar, dist\pulsar\libvela_core.a (sem std, para o Pulsar OS).

  Precisa de: Rust (rustup), MinGW-w64 gcc + mingw32-make no PATH (TDM-GCC
  ou MSYS2 mingw64) e, para o vela-tool, o Build Tools do Visual Studio (C++).
  As dependencias do motor (BearSSL, QuickJS, SDL2...) sao baixadas e
  conferidas por SHA-256 na primeira vez.

.EXAMPLE
  .\scripts\build.ps1                 # vela.exe + testes
  .\scripts\build.ps1 -Run            # compila e abre o navegador
  .\scripts\build.ps1 -All            # tudo: testes, lint, Pulsar, seguranca, sites
  .\scripts\build.ps1 -NoTest         # so compila
  .\scripts\build.ps1 -InstallRust    # instala o rustup se faltar
#>
[CmdletBinding()]
param(
    [switch]$DebugBuild,    # perfil debug em vez de release
    [switch]$NoTest,        # pula os testes
    [switch]$Lint,          # cargo fmt --check + clippy -D warnings
    [switch]$Pulsar,        # biblioteca sem std para o Pulsar OS
    [switch]$Sites,         # abre sites reais e confere se nada quebrou
    [switch]$Security,      # simula um backdoor lendo a memoria do Vela
    [switch]$Run,           # abre o vela.exe no fim
    [switch]$All,           # Lint + Pulsar + Sites + Security
    [switch]$InstallRust    # instala o rustup (winget) se nao houver cargo
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
if ($All) { $Lint = $true; $Pulsar = $true; $Sites = $true; $Security = $true }

function Step($msg) { Write-Host "`n==> $msg" -ForegroundColor Cyan }
function Run($exe, [string[]]$argv) {
    & $exe @argv
    if ($LASTEXITCODE -ne 0) { throw "falhou: $exe $($argv -join ' ') (codigo $LASTEXITCODE)" }
}

# ------------------------------------------------------------- toolchain
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path $cargoBin) { $env:Path = "$cargoBin;$env:Path" }
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    if (-not $InstallRust) {
        throw "Rust nao encontrado. Rode de novo com -InstallRust, ou instale de https://rustup.rs"
    }
    Step 'Instalando o rustup (winget)'
    Run winget @('install', '--id', 'Rustlang.Rustup', '-e', '--accept-source-agreements', '--accept-package-agreements', '--silent')
    $env:Path = "$cargoBin;$env:Path"
}
foreach ($t in 'gcc', 'mingw32-make', 'windres') {
    if (-not (Get-Command $t -ErrorAction SilentlyContinue)) {
        throw "'$t' nao encontrado. Instale o MinGW-w64 (ex.: TDM-GCC https://jmeubank.github.io/tdm-gcc/ ou MSYS2 'pacman -S mingw-w64-x86_64-gcc mingw-w64-x86_64-make') e coloque o bin no PATH."
    }
}
Write-Host (& rustc --version)
Write-Host ((& gcc --version)[0])

$profileName = if ($DebugBuild) { 'debug' } else { 'release' }
$cargoProfile = if ($DebugBuild) { @() } else { @('--release') }
$dist = Join-Path $Root 'dist\windows-x64'
New-Item -ItemType Directory -Force $dist | Out-Null

# ----------------------------------------------------------------- lint
if ($Lint) {
    Step 'Formatacao e lint'
    Run cargo @('fmt', '--all', '--check')
    Run cargo @('clippy', '--workspace', '--all-targets', '--', '-D', 'warnings')
}

# ---------------------------------------------------- o navegador (vela.exe)
Step 'Dependencias do motor (download conferido por SHA-256)'
& (Join-Path $PSScriptRoot 'fetch-deps.ps1')

# o .exe distribuido nao pode levar caminhos deste PC (nome do usuario)
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE\.cargo=cargo --remap-path-prefix=$Root=vela"

Step 'Nucleo Rust para o motor (x86_64-pc-windows-gnu)'
Run rustup @('target', 'add', 'x86_64-pc-windows-gnu')
Run cargo @('build', '-p', 'vela-ffi', '--release', '--target', 'x86_64-pc-windows-gnu')

Step 'Motor + janela -> vela.exe'
$wt = Get-ChildItem "$env:USERPROFILE\.cargo\registry\src\*\windows_x86_64_gnu-0.52.*\lib" -Directory -ErrorAction SilentlyContinue | Select-Object -First 1
$makeArgs = @('-C', 'legacy/engine-c', '-f', 'Makefile.host', "-j$([Environment]::ProcessorCount)")
if ($wt) { $makeArgs += "WINTARGETS=$($wt.FullName -replace '\\','/')" }
Run mingw32-make $makeArgs
Copy-Item 'legacy\engine-c\build-host\vela.exe' $dist -Force
& strip (Join-Path $dist 'vela.exe') 2>$null

# ---------------------------------------------------- ferramenta e testes
Step "vela-tool e testes ($profileName)"
Run cargo (@('build', '--workspace') + $cargoProfile)
if (-not $NoTest) { Run cargo @('test', '--workspace') }
Copy-Item "target\$profileName\vela-tool.exe" $dist -Force
Copy-Item 'crates\vela-ffi\include\vela_core.h' $dist -Force

if (-not $NoTest) {
    Step 'Teste do navegador: abre a pagina inicial e salva a tela'
    $shot = Join-Path $dist 'teste-inicio.bmp'
    $p = Start-Process -FilePath (Join-Path $dist 'vela.exe') -ArgumentList '--privado', '--captura', "`"$shot`"", '--espera', '5000' -PassThru -Wait
    if ($p.ExitCode -ne 0 -or -not (Test-Path $shot)) { throw "o vela.exe nao abriu corretamente (codigo $($p.ExitCode))" }
    Write-Host "  janela abriu e desenhou: $shot"
}

if ($Pulsar) {
    Step 'Nucleo sem std para o Pulsar OS (x86_64-unknown-none)'
    Run rustup @('target', 'add', 'x86_64-unknown-none')
    Run cargo @('pulsar')
    $pd = Join-Path $Root 'dist\pulsar'
    New-Item -ItemType Directory -Force $pd | Out-Null
    Copy-Item 'target\x86_64-unknown-none\release\libvela_core.a' $pd -Force
    Copy-Item 'crates\vela-ffi\include\vela_core.h' $pd -Force
}

$tool = Join-Path $dist 'vela-tool.exe'
if ($Security) {
    Step 'Auditoria: backdoor do mesmo usuario tentando ler a memoria'
    Run $tool @('security')
}
if ($Sites) {
    Step 'Sites reais (Shield + cookies + TLS)'
    Run $tool @('sites')
}

Step "Pronto: $dist"
Get-ChildItem $dist | Format-Table Name, Length -AutoSize
if ($Run) { Start-Process (Join-Path $dist 'vela.exe') }
