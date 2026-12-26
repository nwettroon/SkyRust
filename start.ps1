# SkyRust Startup Script
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Set-Location $PSScriptRoot

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Programs\Ollama;$env:PATH"

# تأكد أن Ollama يعمل في الخلفية
try {
    $null = Invoke-RestMethod -Uri "http://127.0.0.1:11434/api/tags" -TimeoutSec 2
} catch {
    Write-Host "جاري تشغيل خادم Ollama في الخلفية..." -ForegroundColor Cyan
    Start-Process -FilePath "ollama" -ArgumentList "serve" -WindowStyle Hidden
    Start-Sleep -Seconds 3
}

if (-not (Test-Path ".\target\release\skyrust.exe")) {
    Write-Host "لم يتم العثور على skyrust.exe — جاري البناء..." -ForegroundColor Yellow
    cargo build --release
}

Write-Host "جاري تشغيل SkyRust..." -ForegroundColor Green
.\target\release\skyrust.exe
