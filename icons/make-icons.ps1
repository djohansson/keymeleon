# Draws the Keymeleon chameleon and writes the tray / menu-bar PNGs next to this script.
# Windows only (System.Drawing). Re-run after changing the drawing; the PNGs are committed.
#   pwsh icons/make-icons.ps1            write all icons
#   pwsh icons/make-icons.ps1 -Preview   also write a large preview to %TEMP%\keymeleon-preview.png
param([switch]$Preview)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$D = [System.Drawing.Drawing2D.LineCap]

# Everything is drawn in a 64x64 box, chameleon facing right.
function New-BodyPath {
    $p = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $p.AddBezier(16, 34, 20, 20, 26, 14, 34, 14)   # back
    $p.AddBezier(34, 14, 40, 14, 42, 9, 47, 10)    # casque (crest on the head)
    $p.AddBezier(47, 10, 54, 12, 60, 22, 61, 29)   # forehead to snout
    $p.AddBezier(61, 29, 60, 34, 54, 37, 49, 37)   # chin
    $p.AddBezier(49, 37, 42, 38, 36, 42, 29, 41)   # belly
    $p.AddBezier(29, 41, 24, 41, 20, 41, 17, 40)
    $p.CloseFigure()
    $p
}

function New-TailPath {
    $p = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $p.AddBezier(19, 37, 12, 36, 5, 39, 5, 47)     # curls down...
    $p.AddBezier(5, 47, 5, 54, 10, 57, 14, 56)     # ...round...
    $p.AddBezier(14, 56, 19, 55, 20, 49, 15, 48)   # ...and in
    $p
}

function New-LegPaths {
    $front = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $front.AddLines([System.Drawing.PointF[]]@([System.Drawing.PointF]::new(45, 36), [System.Drawing.PointF]::new(48, 45), [System.Drawing.PointF]::new(44, 53)))
    $back = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $back.AddLines([System.Drawing.PointF[]]@([System.Drawing.PointF]::new(27, 40), [System.Drawing.PointF]::new(23, 47), [System.Drawing.PointF]::new(28, 53)))
    $front, $back
}

function New-Pen($colorOrBrush, $width) {
    $pen = [System.Drawing.Pen]::new($colorOrBrush, $width)
    $pen.StartCap = $D::Round; $pen.EndCap = $D::Round
    $pen.LineJoin = [System.Drawing.Drawing2D.LineJoin]::Round
    $pen
}

# style: color | paused | template (black shape + alpha, for the macOS menu bar)
function Write-Icon([int]$size, [string]$style, [string]$file) {
    $bmp = [System.Drawing.Bitmap]::new($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.ScaleTransform($size / 64, $size / 64)
    $g.TranslateTransform(0, -2)  # the drawing spans y 9..59: centre it

    $body = New-BodyPath; $tail = New-TailPath; $front, $back = New-LegPaths
    $tailW = 6; $legW = 5
    $fromHex = { param($h) [System.Drawing.ColorTranslator]::FromHtml($h) }

    if ($style -eq 'template') {
        $fill = [System.Drawing.SolidBrush]::new([System.Drawing.Color]::Black)
        $g.FillPath($fill, $body)
        foreach ($leg in $front, $back) { $g.DrawPath((New-Pen ([System.Drawing.Color]::Black) $legW), $leg) }
        $g.DrawPath((New-Pen ([System.Drawing.Color]::Black) $tailW), $tail)
        # Eye: punch a ring out of the head, keep the pupil.
        $g.CompositingMode = 'SourceCopy'
        $g.FillEllipse([System.Drawing.SolidBrush]::new([System.Drawing.Color]::Transparent), 43.5, 17.5, 11, 11)
        $g.CompositingMode = 'SourceOver'
        $g.FillEllipse($fill, 46.5, 20.5, 5, 5)
    } else {
        $c = if ($style -eq 'paused') {
            @{ Outline = '#4A4A4A'; Top = '#BDBDBD'; Bottom = '#8A8A8A'; Eye = '#D6D6D6'; Pupil = '#2B2B2B' }
        } else {
            @{ Outline = '#1C5E27'; Top = '#6FD36B'; Bottom = '#2E9E43'; Eye = '#B8EE8C'; Pupil = '#13311A' }
        }
        $o = 3  # outline thickness
        $outline = & $fromHex $c.Outline
        # Pass 1: everything a bit fatter in the outline colour, so overlapping parts share one outline.
        $g.FillPath([System.Drawing.SolidBrush]::new($outline), $body)
        $g.DrawPath((New-Pen $outline $o), $body)
        foreach ($leg in $front, $back) { $g.DrawPath((New-Pen $outline ($legW + $o)), $leg) }
        $g.DrawPath((New-Pen $outline ($tailW + $o)), $tail)
        # Pass 2: the fill, light on the back, darker towards the belly.
        $grad = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
            [System.Drawing.PointF]::new(0, 10), [System.Drawing.PointF]::new(0, 58), (& $fromHex $c.Top), (& $fromHex $c.Bottom))
        $g.FillPath($grad, $body)
        foreach ($leg in $front, $back) { $g.DrawPath((New-Pen $grad $legW), $leg) }
        $g.DrawPath((New-Pen $grad $tailW), $tail)
        # Turret eye with a small pupil.
        $g.FillEllipse([System.Drawing.SolidBrush]::new((& $fromHex $c.Eye)), 43.5, 17.5, 11, 11)
        $g.DrawEllipse([System.Drawing.Pen]::new($outline, 2), 43.5, 17.5, 11, 11)
        $g.FillEllipse([System.Drawing.SolidBrush]::new((& $fromHex $c.Pupil)), 47, 21, 5, 5)
    }
    $g.Dispose()
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

$win = Join-Path $PSScriptRoot 'windows'
$mac = Join-Path $PSScriptRoot 'mac'
New-Item -ItemType Directory -Force $win, $mac | Out-Null
# Tray sizes for 100% ... 300% display scaling.
foreach ($s in 16, 20, 24, 28, 32, 40, 48) {
    Write-Icon $s 'color' (Join-Path $win "tray-$s.png")
    Write-Icon $s 'paused' (Join-Path $win "tray-paused-$s.png")
}
# Menu bar: 18 pt, plus @2x for Retina.
Write-Icon 18 'template' (Join-Path $mac 'MenuBarIcon.png')
Write-Icon 36 'template' (Join-Path $mac 'MenuBarIcon@2x.png')

if ($Preview) {
    Write-Icon 256 'color' (Join-Path $env:TEMP 'keymeleon-preview.png')
}
