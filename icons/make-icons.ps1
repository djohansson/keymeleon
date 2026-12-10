# Draws the Keymeleon chameleon and writes the tray / menu-bar PNGs next to this script.
# Windows only (System.Drawing). Re-run after changing the drawing; the PNGs are committed.
#   pwsh icons/make-icons.ps1            write all icons
#   pwsh icons/make-icons.ps1 -Preview   also write a large preview to %TEMP%\keymeleon-preview.png
param([switch]$Preview)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

# Flat and geometric: one colour, no outlines. Drawn in a 64x64 box (y down), facing left.
# Shapes drawn with the same brush merge into one silhouette.

# Tail centre line with its thickness: out of the rump, down the right, then a spiral rolling inwards.
function Get-Tail {
    $cx = 48; $cy = 51; $r0 = 10.5
    $p0 = 50, 32; $p1 = 60, 36; $p2 = ($cx + $r0), $cy   # quadratic Bezier into the spiral
    for ($t = 0.0; $t -lt 1; $t += 0.02) {
        $u = 1 - $t
        [pscustomobject]@{
            X = $u * $u * $p0[0] + 2 * $u * $t * $p1[0] + $t * $t * $p2[0]
            Y = $u * $u * $p0[1] + 2 * $u * $t * $p1[1] + $t * $t * $p2[1]
            R = 6.5 - 3.3 * $t
        }
    }
    # No outlines in this style, so the coils need real gaps: they move in ~7 units per turn,
    # and are at most ~3.2 + 1.8 thick.
    $turns = 1.3
    for ($t = 0.0; $t -le 1; $t += 0.01) {
        $a = $t * $turns * 2 * [math]::PI      # clockwise on screen, starting on the right
        $r = $r0 * (1 - 0.87 * $t)
        [pscustomobject]@{ X = $cx + $r * [math]::Cos($a); Y = $cy + $r * [math]::Sin($a); R = 3.2 - 1.9 * $t }
    }
}

$Eye = @{ X = 18; Y = 27; R = 6; Pupil = 2.8 }

function Draw-Chameleon($g, $brush) {
    # Body (a dome) and head reach a little below the belly line; the cut below makes it flat.
    $g.FillEllipse($brush, 21, 15, 34, 32)
    $g.FillEllipse($brush, 8, 19, 22, 22)
    $g.FillRectangle($brush, 19, 30, 20, 12)   # no notch between chin and belly
    $crest = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $crest.AddBezier(12, 24, 15, 16, 20, 11, 26, 10)
    $crest.AddBezier(26, 10, 29, 12, 31, 18, 33, 25)
    $crest.CloseFigure()
    $g.FillPath($brush, $crest)

    # Flat underside: cut everything below the belly line (y = 40) along a whole pixel row, so the
    # edge is one crisp line at every icon size. The tail is drawn after the cut.
    $p = [System.Drawing.PointF[]]@([System.Drawing.PointF]::new(0, 40))
    $g.Transform.TransformPoints($p)
    $saved = $g.Transform; $g.ResetTransform()
    $g.CompositingMode = 'SourceCopy'; $g.SmoothingMode = 'None'
    $g.FillRectangle([System.Drawing.SolidBrush]::new([System.Drawing.Color]::Transparent), 0, [math]::Round($p[0].Y), 10000, 10000)
    $g.CompositingMode = 'SourceOver'; $g.SmoothingMode = 'AntiAlias'
    $g.Transform = $saved

    foreach ($s in Get-Tail) {
        $g.FillEllipse($brush, [single]($s.X - $s.R), [single]($s.Y - $s.R), [single](2 * $s.R), [single](2 * $s.R))
    }
}

# Eye (white, or cut out for the template), then the pupil.
function Draw-Face($g, $eyeBrush, $pupilBrush) {
    $g.CompositingMode = 'SourceCopy'
    $g.FillEllipse($eyeBrush, [single]($Eye.X - $Eye.R), [single]($Eye.Y - $Eye.R), [single](2 * $Eye.R), [single](2 * $Eye.R))
    $g.CompositingMode = 'SourceOver'
    $g.FillEllipse($pupilBrush, [single]($Eye.X - 1.4 - $Eye.Pupil), [single]($Eye.Y - $Eye.Pupil), [single](2 * $Eye.Pupil), [single](2 * $Eye.Pupil))
}

# Measure the drawing once, so every icon is scaled and centred to fill the box with a small
# margin and nothing gets clipped.
function Get-Fit {
    $n = 128; $k = $n / 64
    $bmp = [System.Drawing.Bitmap]::new($n, $n, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.ScaleTransform($k / 2, $k / 2); $g.TranslateTransform(32, 32)  # half size, offset: room to overflow
    Draw-Chameleon $g ([System.Drawing.Brushes]::Black)
    $g.Dispose()
    $x0 = $n; $y0 = $n; $x1 = 0; $y1 = 0
    for ($y = 0; $y -lt $n; $y++) { for ($x = 0; $x -lt $n; $x++) {
        if ($bmp.GetPixel($x, $y).A -gt 0) { $x0 = [math]::Min($x0, $x); $x1 = [math]::Max($x1, $x); $y0 = [math]::Min($y0, $y); $y1 = [math]::Max($y1, $y) }
    } }
    $bmp.Dispose()
    $toUnits = { param($p) $p / ($k / 2) - 32 }
    $bx0 = & $toUnits $x0; $bx1 = & $toUnits ($x1 + 1); $by0 = & $toUnits $y0; $by1 = & $toUnits ($y1 + 1)
    $margin = 1
    @{ Scale = (64 - 2 * $margin) / [math]::Max($bx1 - $bx0, $by1 - $by0); CX = ($bx0 + $bx1) / 2; CY = ($by0 + $by1) / 2 }
}

# style: color | paused | template (black shape + alpha, for the macOS menu bar)
function Write-Icon([int]$size, [string]$style, [string]$file) {
    $bmp = [System.Drawing.Bitmap]::new($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($size / 64, $size / 64)
    $g.TranslateTransform(32, 32); $g.ScaleTransform($Fit.Scale, $Fit.Scale); $g.TranslateTransform(-$Fit.CX, -$Fit.CY)
    $brush = { param($h) [System.Drawing.SolidBrush]::new([System.Drawing.ColorTranslator]::FromHtml($h)) }

    switch ($style) {
        'template' {
            Draw-Chameleon $g ([System.Drawing.Brushes]::Black)
            Draw-Face $g ([System.Drawing.SolidBrush]::new([System.Drawing.Color]::Transparent)) ([System.Drawing.Brushes]::Black)
        }
        default {
            $body, $pupil = if ($style -eq 'paused') { '#9A9A9A', '#3A3A3A' } else { '#2DB24A', '#123A1C' }
            Draw-Chameleon $g (& $brush $body)
            Draw-Face $g ([System.Drawing.Brushes]::White) (& $brush $pupil)
        }
    }
    $g.Dispose()
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

$Fit = Get-Fit
$win = Join-Path $PSScriptRoot 'windows'
$mac = Join-Path $PSScriptRoot 'mac'
New-Item -ItemType Directory -Force $win, $mac | Out-Null
# Tray sizes for 100% ... 300% display scaling.
foreach ($s in 16, 20, 24, 28, 32, 40, 48) {
    Write-Icon $s 'color' (Join-Path $win "tray-$s.png")
    Write-Icon $s 'paused' (Join-Path $win "tray-paused-$s.png")
}
# For the README.
Write-Icon 128 'color' (Join-Path $PSScriptRoot 'keymeleon.png')
# Menu bar: 18 pt, plus @2x for Retina.
Write-Icon 18 'template' (Join-Path $mac 'MenuBarIcon.png')
Write-Icon 36 'template' (Join-Path $mac 'MenuBarIcon@2x.png')

if ($Preview) {
    Write-Icon 256 'color' (Join-Path $env:TEMP 'keymeleon-preview.png')
}
