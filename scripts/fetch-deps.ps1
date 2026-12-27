<#
.SYNOPSIS
  Baixa as dependencias em C do Vela (scripts\deps.txt), confere o SHA-256
  de cada uma, extrai e aplica as correcoes de scripts\patches\.
  Por padrao so o QuickJS (third_party\quickjs); -Legacy traz tambem as do
  motor C antigo. So baixa o que ainda nao existe.
#>
[CmdletBinding()]
param([switch]$Force, [switch]$Legacy)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$Dl = Join-Path $Root 'third_party\dl'
New-Item -ItemType Directory -Force $Dl | Out-Null
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$want = @('all', 'windows')
if ($Legacy) { $want += @('legacy', 'legacy-win') }
foreach ($line in Get-Content (Join-Path $PSScriptRoot 'deps.txt')) {
    if ($line -match '^\s*(#|$)') { continue }
    $name, $plat, $kind, $sha, $dest, $url = ($line -split '\s+') | Where-Object { $_ }
    if ($want -notcontains $plat) { continue }
    $target = Join-Path $Root $dest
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

# correcoes locais (scripts\patches\*.txt): exatas e idempotentes.
# A primeira linha de cada patch e o arquivo, a partir da raiz.
foreach ($pf in Get-ChildItem (Join-Path $PSScriptRoot 'patches') -Filter *.txt -ErrorAction SilentlyContinue) {
    $p = [IO.File]::ReadAllText($pf.FullName) -replace "`r`n", "`n"
    $rel = ($p -split "`n")[0].Trim()
    $targets = @(Join-Path $Root $rel)
    if ($Legacy -and $rel.StartsWith('third_party/')) { $targets += Join-Path $Root ('legacy/engine-c/' + $rel) }
    $old = [regex]::Match($p, "(?ms)^--- antes\n(.*?)^--- depois\n").Groups[1].Value
    $new = [regex]::Match($p, "(?ms)^--- depois\n(.*?)^--- fim").Groups[1].Value
    foreach ($target in $targets) {
        if (-not (Test-Path $target)) { continue }
        $t = [IO.File]::ReadAllText($target)
        if ($t.Contains($new)) { continue }
        $i = $t.IndexOf($old)
        if ($i -lt 0) { throw "o patch $($pf.Name) nao casa com $target (a dependencia mudou?)" }
        [IO.File]::WriteAllText($target, $t.Substring(0, $i) + $new + $t.Substring($i + $old.Length))
        Write-Host "  patch aplicado: $($pf.Name) -> $target"
    }
}
Write-Host "  dependencias prontas"
