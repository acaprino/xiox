# Optional CPU model for Cleanup. Run as the Windows user who runs Xiox.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$local = [Environment]::GetFolderPath('LocalApplicationData')
$homeDir = Join-Path $local 'Xiox'
$target = Join-Path $homeDir 'DiskSage'
if (Test-Path -LiteralPath $target) {
    throw "DiskSage already exists at $target. No files were replaced."
}
if ((Test-Path -LiteralPath $homeDir) -and ((Get-Item -LiteralPath $homeDir).Attributes -band [IO.FileAttributes]::ReparsePoint)) {
    throw "Cannot install through a link at $homeDir."
}
$stage = Join-Path $homeDir ('DiskSage-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null

function Get-VerifiedAsset([string]$Url, [string]$Name, [string]$Hash) {
    $file = Join-Path $stage $Name
    & "$env:SystemRoot\System32\curl.exe" --disable --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --retry 2 --max-time 900 --output $file $Url
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $Hash) {
        throw "Download or checksum failed for $Name. Incomplete files are in $stage."
    }
}

$release = 'https://github.com/ggml-org/llama.cpp/releases/download/b11669'
$model = 'https://huggingface.co/Microck/DiskSage-0.8B-GGUF/resolve/9fbbcd054a5bc6c6e2f3e3fa5b2ac7e19dcb107a'
Get-VerifiedAsset "$release/llama-b11669-bin-win-cpu-x64.zip" 'cpu.zip' '37b3efcf962847ca869745fd4ccf7f5e7e8dacfeff9fa3523b4ca8cdc66d632b'
Get-VerifiedAsset "$model/DiskSage-0.8B-Q4_K_M.gguf" 'DiskSage-0.8B-Q4_K_M.gguf' '44b0eb29b2b5f0626c3c6ebf0e7971a24755552c6c734c5cde8764dde809d849'
Get-VerifiedAsset "$model/prompt-template.txt" 'prompt-template.txt' 'd777c8167f77c68abc1a269ce0a66cb039c52c2a43b01b02ed943a89e21f6f7d'
Get-VerifiedAsset "$model/LICENSE" 'LICENSE' 'bbedc3fda3305820b977265f01b8619d87570a6739de3a5582c3464840f1e57a'
Get-VerifiedAsset "$model/NOTICE" 'NOTICE' '0d6a7ce97913c8bf7d80b2309c570f90a517a6dbe6e61c4a386ae5be08dd9eec'
$archive = Join-Path $stage 'cpu.zip'
Expand-Archive -LiteralPath $archive -DestinationPath (Join-Path $stage 'cpu')
Remove-Item -LiteralPath $archive
[IO.Directory]::Move($stage, $target)
Write-Output "Installed DiskSage in $target"
