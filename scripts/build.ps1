<#
.SYNOPSIS
  Compila o navegador Vela para Windows: dist\windows-x64\vela.exe

.DESCRIPTION
  Gera em dist\windows-x64\:
    vela.exe          O NAVEGADOR, todo em Rust (o unico C e o QuickJS), um arquivo so
    vela-tool.exe     ferramenta de desenvolvimento (sites, Shield, auditoria)
    vela_core.h       API C do nucleo (para o Pulsar OS)
  e, com -Pulsar, dist\pulsar\libvela_core.a (sem std, para o Pulsar OS).

  Precisa de: Rust (rustup), um gcc MinGW-w64 no PATH (TDM-GCC ou MSYS2
  mingw64; so para compilar o QuickJS) e, para o vela-tool e os testes, o
  Build Tools do Visual Studio (C++). O QuickJS e baixado e conferido por
  SHA-256 na primeira vez.

.EXAMPLE
  .\scripts\build.ps1                 # vela.exe + testes
  .\scripts\build.ps1 -Run            # compila e abre o navegador
  .\scripts\build.ps1 -All            # tudo: testes, lint, paginas, Pulsar, seguranca, sites
  .\scripts\build.ps1 -NoTest         # so compila
  .\scripts\build.ps1 -InstallRust    # instala o rustup se faltar
#>
[CmdletBinding()]
param(
    [switch]$DebugBuild,    # perfil debug em vez de release
    [switch]$NoTest,        # pula os testes
    [switch]$Lint,          # cargo fmt --check + clippy -D warnings
    [switch]$Pages,         # tests\pages: js.html precisa dar 53/53
    [switch]$Pulsar,        # biblioteca sem std para o Pulsar OS
    [switch]$Sites,         # abre sites reais e confere se nada quebrou
    [switch]$Security,      # simula um backdoor lendo a memoria do Vela
    [switch]$Run,           # abre o vela.exe no fim
    [switch]$All,           # Lint + Pages + Pulsar + Sites + Security
    [switch]$InstallRust    # instala o rustup (winget) se nao houver cargo
)

$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root
if ($All) { $Lint = $true; $Pages = $true; $Pulsar = $true; $Sites = $true; $Security = $true }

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
if (-not (Get-Command gcc -ErrorAction SilentlyContinue)) {
    foreach ($d in 'C:\TDM-GCC-64\bin', 'C:\msys64\mingw64\bin') { if (Test-Path "$d\gcc.exe") { $env:Path = "$d;$env:Path"; break } }
}
foreach ($t in 'gcc', 'ar') {
    if (-not (Get-Command $t -ErrorAction SilentlyContinue)) {
        throw "'$t' nao encontrado. Instale o MinGW-w64 (ex.: TDM-GCC https://jmeubank.github.io/tdm-gcc/ ou MSYS2 'pacman -S mingw-w64-x86_64-gcc') e coloque o bin no PATH. Ele compila o QuickJS (o JavaScript das paginas)."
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
Step 'QuickJS (download conferido por SHA-256)'
& (Join-Path $PSScriptRoot 'fetch-deps.ps1')

# O QuickJS precisa de GCC/Clang (C11 atomico): o vela.exe sai do alvo
# x86_64-pc-windows-gnu. O TDM-GCC nao traz libgcc_eh, que o Rust pede ao
# linkar; uma biblioteca vazia basta (o Rust usa o proprio unwinder).
$gnu = 'x86_64-pc-windows-gnu'
Run rustup @('target', 'add', $gnu)
$shim = Join-Path $Root 'target\mingw-shim'
New-Item -ItemType Directory -Force $shim | Out-Null
$eh = (& gcc '-print-file-name=libgcc_eh.a').Trim()
if (-not (Test-Path $eh) -and -not (Test-Path "$shim\libgcc_eh.a")) {
    Set-Content -Path "$shim\e.c" -Value '' -Encoding ascii
    Run gcc @('-c', "$shim\e.c", '-o', "$shim\e.o")
    Run ar @('rcs', "$shim\libgcc_eh.a", "$shim\e.o")
}
$env:CC_x86_64_pc_windows_gnu = 'gcc'
$env:AR_x86_64_pc_windows_gnu = 'ar'
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = 'gcc'
# o .exe distribuido nao pode levar caminhos deste PC (nome do usuario)
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS = "-L native=$($shim -replace '\\','/') --remap-path-prefix=$env:USERPROFILE\.cargo=cargo --remap-path-prefix=$Root=vela"

Step "Navegador -> vela.exe ($profileName, $gnu)"
Run cargo (@('build', '-p', 'vela', '--target', $gnu) + $cargoProfile)
Copy-Item "target\$gnu\$profileName\vela.exe" $dist -Force
& strip (Join-Path $dist 'vela.exe') 2>$null

# ---------------------------------------------------- ferramenta e testes
Step "vela-tool ($profileName)"
Run cargo (@('build', '-p', 'vela-tool') + $cargoProfile)
Copy-Item "target\$profileName\vela-tool.exe" $dist -Force
Copy-Item 'crates\vela-ffi\include\vela_core.h' $dist -Force

if (-not $NoTest) {
    Step 'Testes (workspace)'
    Run cargo @('test', '--workspace')
    Step 'Testes do motor e da janela com JavaScript (QuickJS)'
    Run cargo @('test', '-p', 'vela-engine', '-p', 'vela', '--target', $gnu)

    Step 'Teste do navegador: pagina inicial desenhada'
    $shot = Join-Path $dist 'teste-inicio.png'
    $p = Start-Process -FilePath (Join-Path $dist 'vela.exe') -ArgumentList '--privado', '--captura', "`"$shot`"", '--espera', '3000' -PassThru -Wait
    if ($p.ExitCode -ne 0 -or -not (Test-Path $shot)) { throw "o vela.exe nao desenhou a pagina inicial (codigo $($p.ExitCode))" }
    Write-Host "  ok: $shot"
}

if ($Pages) {
    Step 'Paginas de teste (tests\pages): JavaScript 53/53'
    $py = Get-Command python -ErrorAction SilentlyContinue
    if (-not $py) { throw 'python nao encontrado (serve as paginas de teste em http://127.0.0.1:8765)' }
    $srv = Start-Process -FilePath $py.Source -ArgumentList '-m', 'http.server', '8765', '--bind', '127.0.0.1' -WorkingDirectory (Join-Path $Root 'tests\pages') -PassThru -WindowStyle Hidden
    try {
        Start-Sleep 1
        $log = Join-Path $dist 'teste-js.log'
        $p = Start-Process -FilePath (Join-Path $dist 'vela.exe') -ArgumentList '--privado', 'http://127.0.0.1:8765/js.html', '--log', "`"$log`"", '--captura', "`"$(Join-Path $dist 'teste-js.png')`"", '--espera', '15000' -PassThru -Wait
        $res = Select-String -Path $log -Pattern 'RESUMO (\d+)/(\d+)' | Select-Object -Last 1
        if (-not $res) { throw "js.html nao terminou (veja $log)" }
        $m = $res.Matches[0]
        Write-Host "  $($m.Value)"
        if ($m.Groups[1].Value -ne $m.Groups[2].Value) { throw "js.html: $($m.Value) (veja $log)" }
        foreach ($pg in 'grid', 'css') {
            $p = Start-Process -FilePath (Join-Path $dist 'vela.exe') -ArgumentList '--privado', "http://127.0.0.1:8765/$pg.html", '--captura', "`"$(Join-Path $dist "teste-$pg.png")`"", '--espera', '8000' -PassThru -Wait
            if ($p.ExitCode -ne 0) { throw "$pg.html falhou" }
        }
        Write-Host "  capturas: $dist\teste-*.png"
    } finally {
        Stop-Process -Id $srv.Id -ErrorAction SilentlyContinue
    }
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
