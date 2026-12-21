# The release pipeline runs this after Inno Setup and before making the portable ZIP.
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$bundle = Join-Path $root 'release'
$exe = Join-Path $bundle 'xiox-ui.exe'
foreach ($dir in 'profiles', 'models', 'runtime', 'cache') {
    if (Test-Path -LiteralPath (Join-Path $bundle $dir)) {
        throw "Expected a clean portable build. Found $dir."
    }
}

# Only the installed window requests elevation. A portable user can still choose Run as administrator.
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$mt = Get-ChildItem -LiteralPath $kits -Directory -Filter '10.*' |
    Sort-Object Name -Descending |
    ForEach-Object { Join-Path $_.FullName 'x64\mt.exe' } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1
if (-not $mt) { throw 'Windows SDK manifest tool not found.' }
$manifest = Join-Path $root 'apps\desktop\src-tauri\xiox-ui.dev.manifest'
& $mt -nologo -manifest $manifest "-outputresource:$exe;#1"
if ($LASTEXITCODE) { throw 'Could not embed the portable manifest.' }
$actual = Join-Path $root 'target\portable.manifest'
& $mt -nologo "-inputresource:$exe;#1" "-out:$actual"
if ($LASTEXITCODE) { throw 'Could not read the portable manifest.' }
$xml = [xml](Get-Content -LiteralPath $actual -Raw)
if ($xml.assembly.trustInfo.security.requestedPrivileges.requestedExecutionLevel.level -ne 'asInvoker') {
    throw 'The portable window must start without requesting elevation.'
}

& "$PSScriptRoot\install-embeddinggemma.ps1" -Portable
& "$PSScriptRoot\install-disksage.ps1" -Portable
Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $bundle 'models\EmbeddingGemma\LICENSE')
$runtime = Join-Path $bundle 'runtime\llama.cpp'
foreach ($program in 'llama-server.exe', 'llama-completion.exe') {
    & (Join-Path $runtime $program) --version
    if ($LASTEXITCODE) { throw "Cannot start $program in the portable distribution." }
}
