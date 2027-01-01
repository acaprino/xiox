# Private installer shared by the two optional CPU models.
param(
    [Parameter(Mandatory)][ValidateSet('DiskSage', 'EmbeddingGemma')][string]$ModelName,
    [Parameter(Mandatory)][scriptblock]$DownloadModel,
    [switch]$Portable
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
if ($Portable) {
    $bundle = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\release'))
    $homeDir = Join-Path $bundle 'models'
} else {
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    if (-not [IO.Path]::IsPathRooted($local)) { throw 'No local application data folder.' }
    $homeDir = [IO.Path]::GetFullPath((Join-Path $local 'Xiox'))
}
$target = Join-Path $homeDir $ModelName
if (Test-Path -LiteralPath $target) {
    throw "$ModelName already exists at $target. No files were replaced."
}
if ((Test-Path -LiteralPath $homeDir) -and ((Get-Item -LiteralPath $homeDir).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "Cannot install through a link at $homeDir."
}
$stage = Join-Path $homeDir ($ModelName + '-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null

function Get-VerifiedAsset([string]$Url, [string]$Name, [string]$Hash) {
    $file = Join-Path $stage $Name
    & "$env:SystemRoot\System32\curl.exe" --disable --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --retry 2 --max-time 900 --output $file $Url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $Hash) {
        throw "Download or checksum failed for $Name. Incomplete files are in $stage."
    }
}

& $DownloadModel
$runtime = if ($Portable) { Join-Path $bundle 'runtime\llama.cpp' } else { Join-Path $stage 'cpu' }
if (-not (Test-Path -LiteralPath $runtime)) {
    $release = 'https://github.com/ggml-org/llama.cpp/releases/download/b11669'
    Get-VerifiedAsset "$release/llama-b11669-bin-win-cpu-x64.zip" 'cpu.zip' '37b3efcf962847ca869745fd4ccf7f5e7e8dacfeff9fa3523b4ca8cdc66d632b'
    $archive = Join-Path $stage 'cpu.zip'
    if ($Portable) {
        # Ship the two launchers and their libraries, leaving out unrelated tools and benchmarks.
        New-Item -ItemType Directory -Path $runtime | Out-Null
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            foreach ($entry in $zip.Entries) {
                if ($entry.Name -notin 'llama-server.exe','llama-completion.exe' -and
                    $entry.Name -notlike '*.dll' -and $entry.Name -notlike 'LICENSE*') { continue }
                if ($entry.Name -like '*-impl.dll' -and
                    $entry.Name -notin 'llama-server-impl.dll','llama-completion-impl.dll') { continue }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $runtime $entry.Name))
            }
        } finally {
            $zip.Dispose()
        }
    } else {
        Expand-Archive -LiteralPath $archive -DestinationPath $runtime
    }
    Remove-Item -LiteralPath $archive
    if ($Portable) {
        Get-VerifiedAsset 'https://raw.githubusercontent.com/ggml-org/llama.cpp/b11669/LICENSE' 'LICENSE-llama.cpp' '94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d'
        Move-Item -LiteralPath (Join-Path $stage 'LICENSE-llama.cpp') -Destination $runtime
    }
}
if ([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($stage)) -ne $homeDir -or
    [IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($target)) -ne $homeDir) {
    throw 'Unexpected installation path.'
}
[IO.Directory]::Move($stage, $target)
Write-Output "Installed $ModelName in $target"
