# Builds Velora.exe and Velora-Setup.exe into dist\.  Usage: .\build.ps1 [-Test]
param([switch]$Test)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "$PSScriptRoot\target" }
function Invoke-Cargo { cargo @args; if ($LASTEXITCODE) { throw "cargo $args failed" } }

# Keep local folder names out of the released programs.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$HOME\.cargo" }
# vcruntime140.dll is linked in because a clean Windows does not have it. The rest (ucrt) comes with Windows 10.
$env:RUSTFLAGS = "-C target-feature=+crt-static -C link-arg=/NODEFAULTLIB:libucrt.lib -C link-arg=/DEFAULTLIB:ucrt.lib --remap-path-prefix=$cargoHome=cargo --remap-path-prefix=$PSScriptRoot=velora"
New-Item -ItemType Directory -Force dist | Out-Null
Remove-Item dist\Madify.exe, dist\Madify-Setup.exe -ErrorAction SilentlyContinue
if ($Test) { Invoke-Cargo test -p velora }
Invoke-Cargo build --release -p velora
Copy-Item "$target\release\velora.exe" dist\Velora.exe -Force
# The installer embeds dist\Velora.exe, so it is tested and built second.
if ($Test) { Invoke-Cargo test -p velora-setup }
Invoke-Cargo build --release -p velora-setup
Copy-Item "$target\release\velora-setup.exe" dist\Velora-Setup.exe -Force
# Tanda tangani bila sertifikat tersedia. Tanpa ini pembaruan Authenticode hanya aktif setelah rilis ditandatangani.
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
if ($signtool -and ($env:VELORA_SIGN_PFX -or $env:VELORA_SIGN_THUMBPRINT)) {
  foreach ($exe in @('dist\Velora.exe', 'dist\Velora-Setup.exe')) {
    if ($env:VELORA_SIGN_PFX) {
      $args = @('sign', '/fd', 'SHA256', '/td', 'SHA256', '/tr', 'http://timestamp.digicert.com', '/f', $env:VELORA_SIGN_PFX)
      if ($env:VELORA_SIGN_PASSWORD) { $args += @('/p', $env:VELORA_SIGN_PASSWORD) }
      $args += $exe
    } else {
      $args = @('sign', '/fd', 'SHA256', '/td', 'SHA256', '/tr', 'http://timestamp.digicert.com', '/sha1', $env:VELORA_SIGN_THUMBPRINT, $exe)
    }
    & $signtool.FullName @args
    if ($LASTEXITCODE) { throw "signtool failed for $exe" }
  }
} elseif (-not $env:VELORA_SIGN_PFX -and -not $env:VELORA_SIGN_THUMBPRINT) {
  Write-Warning 'Velora.exe and Velora-Setup.exe are unsigned. Set VELORA_SIGN_PFX or VELORA_SIGN_THUMBPRINT to Authenticode-sign the release.'
}
Get-ChildItem dist\*.exe | ForEach-Object { '{0,-18} {1,8:N0} KB  {2}' -f $_.Name, ($_.Length / 1KB), (Get-FileHash $_ -Algorithm SHA256).Hash }
