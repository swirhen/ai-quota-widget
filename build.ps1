<#
.SYNOPSIS
    AI Quota Widget をビルドしてインストーラー（NSIS）と実行ファイルを作る
.DESCRIPTION
    ビルド結果は OneDrive の同期対象から外すため、リポジトリの外（~\.cargo-target\ai-quota-widget）に出す。
    インストーラーは <ビルド先>\release\bundle\nsis\、実行ファイルは <ビルド先>\release\ にできる。
#>
# npm や cargo は情報メッセージも標準エラーに出すので、Stop にすると途中で止まる。成否は終了コードで見る
$ErrorActionPreference = "Continue"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
Set-Location $PSScriptRoot
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\Program Files\nodejs;$env:Path"
$env:CARGO_TARGET_DIR = Join-Path $env:USERPROFILE ".cargo-target\ai-quota-widget"
if (-not (Test-Path "node_modules")) { npm.cmd install }
npm.cmd run tauri build
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host ""
Write-Host "インストーラー: $env:CARGO_TARGET_DIR\release\bundle\nsis\" -ForegroundColor Green
Write-Host "実行ファイル  : $env:CARGO_TARGET_DIR\release\ai-quota-widget.exe" -ForegroundColor Green
