# Builds dist\Velora-<version>.msix for the Microsoft Store.  Usage: .\build-msix.ps1 [-SkipBuild] [-Test]
# Name, Publisher and PublisherDisplayName in store\identity.json must match Partner Center > Product identity.
# -Test makes an unsigned package that can be installed locally with Add-AppxPackage -AllowUnsigned.
param([switch]$SkipBuild, [switch]$Test)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
if (-not $SkipBuild) { & .\build.ps1 }
$kit = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $kit) { throw 'The Windows SDK (makeappx.exe) is not installed.' }
$version = ([regex]'(?m)^version = "(.+?)"').Match((Get-Content Cargo.toml -Raw)).Groups[1].Value
$id = Get-Content store\identity.json -Raw | ConvertFrom-Json
if ($Test) { $id.Publisher += ', OID.2.25.311729368913984317654407730594956997722=1' }

$work = 'dist\msix'
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
New-Item -ItemType Directory "$work\Assets" | Out-Null
Copy-Item dist\Velora.exe $work

Add-Type -AssemblyName System.Drawing
$icon = [Drawing.Image]::FromFile("$PSScriptRoot\assets\icon.png")
function Save-Logo([string]$name, [int]$w, [int]$h, [double]$fill) {
  $b = New-Object Drawing.Bitmap $w, $h
  $g = [Drawing.Graphics]::FromImage($b)
  $g.InterpolationMode = 'HighQualityBicubic'; $g.PixelOffsetMode = 'HighQuality'
  $s = [Math]::Min($w, $h) * $fill
  $g.DrawImage($icon, [Drawing.RectangleF]::new(($w - $s) / 2, ($h - $s) / 2, $s, $s))
  $g.Dispose(); $b.Save("$PSScriptRoot\$work\Assets\$name.png", [Drawing.Imaging.ImageFormat]::Png); $b.Dispose()
}
foreach ($scale in 100, 125, 150, 200, 400) {
  $k = $scale / 100
  Save-Logo "StoreLogo.scale-$scale" ([Math]::Ceiling(50 * $k)) ([Math]::Ceiling(50 * $k)) 1
  Save-Logo "Square44x44Logo.scale-$scale" (44 * $k) (44 * $k) 1
  Save-Logo "Square71x71Logo.scale-$scale" ([Math]::Ceiling(71 * $k)) ([Math]::Ceiling(71 * $k)) 0.72
  Save-Logo "Square150x150Logo.scale-$scale" ([Math]::Ceiling(150 * $k)) ([Math]::Ceiling(150 * $k)) 0.6
  Save-Logo "Wide310x150Logo.scale-$scale" ([Math]::Ceiling(310 * $k)) ([Math]::Ceiling(150 * $k)) 0.6
  Save-Logo "Square310x310Logo.scale-$scale" ([Math]::Ceiling(310 * $k)) ([Math]::Ceiling(310 * $k)) 0.6
}
foreach ($t in 16, 24, 32, 48, 256) {
  Save-Logo "Square44x44Logo.targetsize-$t" $t $t 1
  Save-Logo "Square44x44Logo.targetsize-${t}_altform-unplated" $t $t 1
  Save-Logo "Square44x44Logo.targetsize-${t}_altform-lightunplated" $t $t 1
}
$icon.Dispose()

$xml = Get-Content store\AppxManifest.xml -Raw
$values = @{ Name = $id.Name; Publisher = $id.Publisher; PublisherDisplayName = $id.PublisherDisplayName; DisplayName = $id.DisplayName; Version = "$version.0" }
foreach ($k in $values.Keys) { $xml = $xml.Replace("{$k}", [Security.SecurityElement]::Escape($values[$k])) }
[IO.File]::WriteAllText("$PSScriptRoot\$work\AppxManifest.xml", $xml)

function Invoke-Kit { $exe, $rest = $args; $log = & (Join-Path $kit.DirectoryName $exe) @rest; if ($LASTEXITCODE) { throw "$exe failed:`n$($log -join "`n")" } }
$pri = 'dist\priconfig.xml'
Invoke-Kit makepri.exe createconfig /cf $pri /dq en-US /o
Invoke-Kit makepri.exe new /pr $work /cf $pri /mn "$work\AppxManifest.xml" /of "$work\resources.pri" /o
Remove-Item $pri
$out = if ($Test) { "dist\Velora-$version-test.msix" } else { "dist\Velora-$version.msix" }
Invoke-Kit makeappx.exe pack /d $work /p $out /o
Remove-Item -Recurse -Force $work
if ($id.Publisher -like 'CN=00000000-*') {
  if (-not $Test) { throw 'store\identity.json still holds placeholder values: the Store will reject this package.' }
  Write-Warning 'store\identity.json still holds placeholder values: the Store will reject this package.'
}
Get-Item $out | ForEach-Object { '{0}  {1:N0} KB' -f $_.Name, ($_.Length / 1KB) }
