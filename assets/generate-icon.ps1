$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

function Paint-LumeIcon($size) {
    $bitmap = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [Drawing.Graphics]::FromImage($bitmap)
    $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
    $g.ScaleTransform($size / 64.0, $size / 64.0)
    $tile = [Drawing.Drawing2D.GraphicsPath]::new()
    $tile.AddArc(2, 2, 30, 30, 180, 90)
    $tile.AddArc(32, 2, 30, 30, 270, 90)
    $tile.AddArc(32, 32, 30, 30, 0, 90)
    $tile.AddArc(2, 32, 30, 30, 90, 90)
    $tile.CloseFigure()
    $background = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.RectangleF]::new(0,0,64,64), [Drawing.ColorTranslator]::FromHtml('#4935BE'), [Drawing.ColorTranslator]::FromHtml('#20195E'), 105.0)
    $g.FillPath($background, $tile)

    $flame = [Drawing.Drawing2D.GraphicsPath]::new()
    $flame.StartFigure()
    $flame.AddBezier(35.0, 10.0, 38.0, 21.0, 48.0, 26.0, 48.0, 37.0)
    $flame.AddBezier(48.0, 37.0, 48.0, 46.0, 41.0, 52.0, 32.0, 52.0)
    $flame.AddBezier(32.0, 52.0, 23.0, 52.0, 16.0, 46.0, 16.0, 37.0)
    $flame.AddBezier(16.0, 37.0, 16.0, 30.0, 21.0, 24.0, 25.0, 22.0)
    $flame.AddBezier(25.0, 22.0, 24.0, 27.0, 25.0, 30.0, 27.0, 31.0)
    $flame.AddBezier(27.0, 31.0, 31.0, 26.0, 34.0, 18.0, 35.0, 10.0)
    $flame.CloseFigure()
    $flame.StartFigure()
    $flame.AddBezier(34.0, 32.0, 30.0, 37.0, 25.0, 40.0, 25.0, 44.0)
    $flame.AddBezier(25.0, 44.0, 25.0, 48.0, 29.0, 50.0, 33.0, 50.0)
    $flame.AddBezier(33.0, 50.0, 37.0, 50.0, 40.0, 47.0, 40.0, 43.0)
    $flame.AddBezier(40.0, 43.0, 40.0, 39.0, 36.0, 36.0, 34.0, 32.0)
    $flame.CloseFigure()
    $light = [Drawing.Drawing2D.LinearGradientBrush]::new([Drawing.RectangleF]::new(15,9,34,44), [Drawing.Color]::White, [Drawing.ColorTranslator]::FromHtml('#C5B9FF'), 88.0)
    $g.FillPath($light, $flame)
    $g.Dispose(); $tile.Dispose(); $flame.Dispose(); $background.Dispose(); $light.Dispose()
    $stream = [IO.MemoryStream]::new()
    $bitmap.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
    $bitmap.Dispose()
    $bytes = $stream.ToArray()
    $stream.Dispose()
    return ,$bytes
}

$sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
$images = @($sizes | ForEach-Object { Paint-LumeIcon $_ })
$writer = [IO.BinaryWriter]::new([IO.File]::Create((Join-Path $PSScriptRoot 'lume.ico')))
try {
    $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    for ($i = 0; $i -lt $sizes.Count; $i++) {
        $dimension = [byte]($sizes[$i] % 256)
        $writer.Write($dimension); $writer.Write($dimension); $writer.Write([uint16]0)
        $writer.Write([uint16]1); $writer.Write([uint16]32)
        $writer.Write([uint32]$images[$i].Length); $writer.Write([uint32]$offset)
        $offset += $images[$i].Length
    }
    foreach ($bytes in $images) { $writer.Write([byte[]]$bytes) }
} finally { $writer.Dispose() }
