param(
    [string]$Version = $(if ($env:AXONING_VERSION) { $env:AXONING_VERSION } else { "latest" }),
    [string]$InstallDir = $(if ($env:AXONING_INSTALL_DIR) { $env:AXONING_INSTALL_DIR } else { "$env:LOCALAPPDATA\axon\bin" })
)
$ErrorActionPreference = "Stop"
$Repo = "Melati-Network/axoning"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$Tag = if ($Version -eq "latest") { (Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest").tag_name } else { $Version }
$Pkg = "axoning-$Tag-win64"
$Base = "https://github.com/$Repo/releases/download/$Tag"
$Tmp = Join-Path $env:TEMP ([System.Guid]::NewGuid().ToString())
New-Item -ItemType Directory -Force -Path $Tmp | Out-Null
try {
    Invoke-WebRequest "$Base/$Pkg.zip" -OutFile "$Tmp\$Pkg.zip"
    Expand-Archive "$Tmp\$Pkg.zip" -DestinationPath $Tmp -Force
    Copy-Item "$Tmp\$Pkg\axoning.exe" "$InstallDir\axoning.exe" -Force
    Write-Host "Installed axoning ($Tag) to $InstallDir\axoning.exe"
} catch {
    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        cargo install --git "https://github.com/$Repo.git" --force
    } else {
        throw
    }
} finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
