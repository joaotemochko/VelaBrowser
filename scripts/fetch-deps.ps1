<#
.SYNOPSIS
  Baixa as dependencias do motor do Vela (scripts\deps.txt), confere o
  SHA-256 de cada uma e extrai em legacy\engine-c\third_party\.
  So baixa o que ainda nao existe.
#>
[CmdletBinding()]
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Tp = Join-Path $Root 'legacy\engine-c\third_party'
$Dl = Join-Path $Tp 'dl'
New-Item -ItemType Directory -Force $Dl | Out-Null
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

foreach ($line in Get-Content (Join-Path $PSScriptRoot 'deps.txt')) {
    if ($line -match '^\s*(#|$)') { continue }
    $name, $plat, $kind, $sha, $dest, $url = ($line -split '\s+') | Where-Object { $_ }
    if ($plat -ne 'all' -and $plat -ne 'windows') { continue }
    $target = Join-Path $Tp $dest
    if ((Test-Path $target) -and -not $Force) { continue }
    $file = if ($kind -eq 'file') { $target } else { Join-Path $Dl "$name.$kind" }
    New-Item -ItemType Directory -Force (Split-Path -Parent $file) | Out-Null
    Write-Host "  baixando $name"
    Invoke-WebRequest -Uri $url -OutFile $file -UseBasicParsing
    $got = (Get-FileHash -Algorithm SHA256 $file).Hash.ToLower()
    if ($got -ne $sha) {
        Remove-Item $file -Force
        throw "SHA-256 de $name nao confere (esperado $sha, veio $got). Download adulterado ou versao trocada."
    }
    if ($kind -ne 'file') {
        New-Item -ItemType Directory -Force $target | Out-Null
        $flag = if ($kind -eq 'txz') { '-xJf' } else { '-xzf' }
        & tar $flag $file --strip-components=1 -C $target
        if ($LASTEXITCODE -ne 0) { throw "falha ao extrair $name" }
    }
}
Write-Host "  dependencias prontas em $Tp"
