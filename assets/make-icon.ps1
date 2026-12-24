# Draws the Velora Browser winged-V aurora mark (transparent background) and writes
# icon.png (512), logo.png (256), and velora.ico (all Windows sizes).
Add-Type -AssemblyName System.Drawing
$dir = $PSScriptRoot
function C($h, $a = 255) { [Drawing.Color]::FromArgb($a, [Convert]::ToInt32($h.Substring(0,2),16), [Convert]::ToInt32($h.Substring(2,2),16), [Convert]::ToInt32($h.Substring(4,2),16)) }

# Left sculpted aero wing (vibrant orchid-violet -> deep royal indigo)
# Cleanly terminates at the shared rounded V-apex (50, 93) with zero stray corner.
$L = 7,15,  15,47, 29,73, 44,88,  47,91, 51,90, 52,84,  46,66, 39,43, 33,21,  25,14, 15,12, 7,15
# Right soaring aurora wing (mint-aqua -> electric cyan -> cobalt blue)
# Wraps cleanly around the V-apex (48, 93) to form an interlocking 3D ribbon fold.
$R = 48,93,  66,73, 83,44, 94,11,  85,9, 75,12, 68,21,  59,42, 51,61, 45,74,  42,82, 43,89, 48,93
# Crisp liquid-light sheen along the upper-right crest
$Gleam = 70,22,  77,14, 86,11, 93,12,  86,28, 77,45, 67,58,  73,43, 75,30, 70,22

function Shape($pts, $x, $y, $k) {
  $p = New-Object Drawing.Drawing2D.GraphicsPath
  $a = for ($i = 0; $i -lt $pts.Count; $i += 2) { New-Object Drawing.PointF (($x + $pts[$i] * $k), ($y + $pts[$i+1] * $k)) }
  $p.AddBeziers([Drawing.PointF[]]$a); $p.CloseFigure(); $p
}
function Lin($x0, $y0, $x1, $y1, $a, $b) {
  New-Object Drawing.Drawing2D.LinearGradientBrush ((New-Object Drawing.PointF $x0,$y0), (New-Object Drawing.PointF $x1,$y1), $a, $b)
}
function Icon($size) {
  $n = 1024; $small = $size -le 32
  $b = New-Object Drawing.Bitmap $n, $n; $g = [Drawing.Graphics]::FromImage($b); $g.SmoothingMode = 'AntiAlias'
  $k = if ($small) { 9.5 } else { 8.3 }
  $x = 512 - 50.5 * $k; $y = 512 - 52.5 * $k
  if (-not $small) {
    foreach ($q in 22, 13, 6) {
      $penL = New-Object Drawing.Pen (C '8b5cf6' 18), $q; $penL.LineJoin = 'Round'; $g.DrawPath($penL, (Shape $L $x $y $k)); $penL.Dispose()
      $penR = New-Object Drawing.Pen (C '00d4ff' 18), $q; $penR.LineJoin = 'Round'; $g.DrawPath($penR, (Shape $R $x $y $k)); $penR.Dispose()
    }
  }
  $bL = Lin ($x+7*$k) ($y+14*$k) ($x+55*$k) ($y+94*$k) (C 'a855f7') (C '3730a3')
  $g.FillPath($bL, (Shape $L $x $y $k)); $bL.Dispose()

  $bR = Lin ($x+94*$k) ($y+10*$k) ($x+43*$k) ($y+93*$k) (C '43f9d8') (C '2563eb')
  $g.FillPath($bR, (Shape $R $x $y $k)); $bR.Dispose()

  $bG = Lin ($x+93*$k) ($y+12*$k) ($x+66*$k) ($y+58*$k) (C 'ffffff' 110) (C '22d3ee' 0)
  $g.FillPath($bG, (Shape $Gleam $x $y $k)); $bG.Dispose()

  $g.Dispose()
  # Downscale step-by-step for crisp anti-aliased edges
  $cur = $b
  while ($cur.Width -gt $size) {
    $s = [math]::Max($size, [int]($cur.Width / 2)); $o = New-Object Drawing.Bitmap $s, $s
    $h = [Drawing.Graphics]::FromImage($o); $h.InterpolationMode = 'HighQualityBicubic'; $h.PixelOffsetMode = 'HighQuality'; $h.CompositingMode = 'SourceCopy'
    $h.DrawImage($cur, (New-Object Drawing.Rectangle 0,0,$s,$s)); $h.Dispose(); $cur = $o
  }
  $cur
}
(Icon 512).Save("$dir\icon.png", [Drawing.Imaging.ImageFormat]::Png)
(Icon 256).Save("$dir\logo.png", [Drawing.Imaging.ImageFormat]::Png)
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$png = foreach ($s in $sizes) { $ms = New-Object IO.MemoryStream; (Icon $s).Save($ms, [Drawing.Imaging.ImageFormat]::Png); , $ms.ToArray() }
$out = New-Object IO.MemoryStream; $w = New-Object IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$sizes.Count); $at = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
  $q = [byte]($sizes[$i] % 256); $w.Write($q); $w.Write($q); $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32)
  $w.Write([uint32]$png[$i].Length); $w.Write([uint32]$at); $at += $png[$i].Length
}
$png | ForEach-Object { $w.Write([byte[]]$_) }
[IO.File]::WriteAllBytes("$dir\velora.ico", $out.ToArray())
Write-Host "Generated refined Velora icon.png, logo.png, and velora.ico."
