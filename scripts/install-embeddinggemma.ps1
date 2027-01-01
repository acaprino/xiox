# Developers uses this CPU model automatically.
param([switch]$Portable)
& "$PSScriptRoot\install-local-model.ps1" -Portable:$Portable -ModelName 'EmbeddingGemma' -DownloadModel {
    $model = 'https://huggingface.co/ngquocvinh/EmbeddingGemma-2-GGUF/resolve/8e83fab7c71a90d8f97ae7cacf6a488f654cb5b6'
    Get-VerifiedAsset "$model/EmbeddingGemma-2-Q4_K_S.gguf" 'EmbeddingGemma-2-Q4_K_S.gguf' '4a9b92529b930be9f6cc858821b5d6ceea46c9631a05bd27f33a6942f46b63f6'
}
