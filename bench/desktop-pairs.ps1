# Windows, PowerShell 7. Use built desktop executables and an installed TeX bin directory in TEX_BIN.
param(
    [Parameter(Mandatory)][string]$Reference,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [Parameter(Mandatory)]
    [ValidateSet('startup','suite','stress','tree','flows','tools','large-main','cadence','input','preview','edits','endurance','memory',
        'relative-search','paced-search','relative-pages','paced-pages','relative-small','paced-small')]
    [string]$Mode,
    [int]$Pairs = 3,
    [string]$ProjectTemp
)
$ErrorActionPreference = 'Stop'
if ($Pairs -lt 3 -or $Pairs % 2 -ne 1) { throw 'Choose an odd number of pairs of at least three.' }
if (!$env:TEX_BIN -or !(Test-Path -LiteralPath $env:TEX_BIN -PathType Container)) {
    throw 'Set TEX_BIN to the TeX binary directory first.'
}
$builds = @{
    pre = (Get-Item -LiteralPath $Reference).FullName
    post = (Get-Item -LiteralPath $Candidate).FullName
}
if ($builds.pre -eq $builds.post) { throw 'Supply two distinct executables.' }
$root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
$null = [System.IO.Directory]::CreateDirectory($root)
$paths = foreach ($i in 1..$Pairs) {
    foreach ($side in 'pre','post') {
        $path = Join-Path $root "results-$side-$Mode-$i.json"
        if (Test-Path -LiteralPath $path) { throw "Output already exists at $path" }
        $path
    }
}
$driver = Join-Path $PSScriptRoot 'desktop.mjs'
$projectArgs = @()
if ($ProjectTemp) {
    if ($Mode -notin 'suite','stress') { throw 'A separate project directory is supported for suite and stress.' }
    $parent = Get-Item -LiteralPath $ProjectTemp
    if (!$parent.PSIsContainer) { throw 'ProjectTemp must be a directory.' }
    $projectArgs = @($parent.FullName)
}
$previous = $env:VT_PWSH
try {
    $env:VT_PWSH = (Get-Process -Id $PID).Path
    for ($i = 0; $i -lt $Pairs; $i++) {
        $order = if ($i % 2) { 'post','pre' } else { 'pre','post' }
        foreach ($side in $order) {
            $index = $i * 2 + [int]($side -eq 'post')
            & node.exe $driver $builds[$side] $Mode $paths[$index] @projectArgs
            if ($LASTEXITCODE -ne 0) { throw "Failed $side run $($i + 1)" }
        }
    }
    $suite = if ($Mode -in 'suite','stress') { 'desktop' } else { $Mode }
    & node.exe (Join-Path $PSScriptRoot 'compare.mjs') $suite @paths
    if ($LASTEXITCODE -ne 0) { throw "Failed comparison for $Mode" }
} finally {
    $env:VT_PWSH = $previous
}
