# Optional CPU model for Cleanup.
param([switch]$Portable)
& "$PSScriptRoot\install-local-model.ps1" -Portable:$Portable -ModelName 'DiskSage' -DownloadModel {
    $model = 'https://huggingface.co/Microck/DiskSage-0.8B-GGUF/resolve/9fbbcd054a5bc6c6e2f3e3fa5b2ac7e19dcb107a'
    Get-VerifiedAsset "$model/DiskSage-0.8B-Q4_K_M.gguf" 'DiskSage-0.8B-Q4_K_M.gguf' '44b0eb29b2b5f0626c3c6ebf0e7971a24755552c6c734c5cde8764dde809d849'
    Get-VerifiedAsset "$model/prompt-template.txt" 'prompt-template.txt' 'd777c8167f77c68abc1a269ce0a66cb039c52c2a43b01b02ed943a89e21f6f7d'
    Get-VerifiedAsset "$model/LICENSE" 'LICENSE' 'bbedc3fda3305820b977265f01b8619d87570a6739de3a5582c3464840f1e57a'
    Get-VerifiedAsset "$model/NOTICE" 'NOTICE' '0d6a7ce97913c8bf7d80b2309c570f90a517a6dbe6e61c4a386ae5be08dd9eec'
}
