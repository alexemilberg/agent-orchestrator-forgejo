# Writes assets/icon-dev.png and assets/icon-dev.ico: the app icon with DEV in
# red across it, which development runs show (see windowIconPath() in
# src/main.ts). Run it on Windows after changing assets/icon.*:
#   powershell -ExecutionPolicy Bypass -File scripts/make-dev-icons.ps1
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing

$assets = Join-Path (Split-Path $PSScriptRoot) "assets"
$red = [Drawing.Color]::FromArgb(255, 255, 45, 45)
$dark = [Drawing.Color]::FromArgb(255, 20, 8, 8)

# At 16 px a font is a smudge, so those letters are placed pixel by pixel.
$pixels = @(
	"###..###.#...#",
	"#..#.#...#...#",
	"#..#.#...#...#",
	"#..#.##...#.#.",
	"#..#.#....#.#.",
	"#..#.#....#.#.",
	"###..###...#.."
)

# Takes a PNG's bytes, returns the marked PNG's bytes.
function Add-DevMark([byte[]] $png) {
	$source = [Drawing.Image]::FromStream([IO.MemoryStream]::new($png))
	$size = $source.Width
	$bitmap = [Drawing.Bitmap]::new($size, $size, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
	$g = [Drawing.Graphics]::FromImage($bitmap)
	$g.DrawImage($source, 0, 0, $size, $size)
	if ($size -lt 24) {
		$left = [int][Math]::Floor(($size - 14) / 2)
		$top = $size - 8
		$g.FillRectangle([Drawing.SolidBrush]::new($dark), 0, $top - 1, $size, 9)
		for ($y = 0; $y -lt $pixels.Count; $y++) {
			for ($x = 0; $x -lt 14; $x++) {
				if ($pixels[$y][$x] -eq "#") { $bitmap.SetPixel($left + $x, $top + $y, $red) }
			}
		}
	} else {
		$g.SmoothingMode = "AntiAlias"
		$g.PixelOffsetMode = "HighQuality"
		$text = [Drawing.Drawing2D.GraphicsPath]::new()
		$text.AddString("DEV", [Drawing.FontFamily]::new("Arial"), [int][Drawing.FontStyle]::Bold, 100, [Drawing.PointF]::new(0, 0), [Drawing.StringFormat]::GenericTypographic)
		# Stretched to nearly the full width and the lower half of the icon.
		$to = [Drawing.RectangleF]::new($size * 0.05, $size * 0.5, $size * 0.9, $size * 0.44)
		$from = $text.GetBounds()
		$fit = [Drawing.Drawing2D.Matrix]::new()
		$fit.Translate($to.X, $to.Y)
		$fit.Scale($to.Width / $from.Width, $to.Height / $from.Height)
		$fit.Translate(-$from.X, -$from.Y)
		$text.Transform($fit)
		# The dark outline keeps the red apart from the white of the icon.
		$outline = [Drawing.Pen]::new($dark, [Math]::Max(2, $size * 0.09))
		$outline.LineJoin = "Round"
		$g.DrawPath($outline, $text)
		$g.FillPath([Drawing.SolidBrush]::new($red), $text)
	}
	$g.Dispose()
	$out = [IO.MemoryStream]::new()
	$bitmap.Save($out, [Drawing.Imaging.ImageFormat]::Png)
	return , $out.ToArray()
}

[IO.File]::WriteAllBytes((Join-Path $assets "icon-dev.png"), (Add-DevMark ([IO.File]::ReadAllBytes((Join-Path $assets "icon.png")))))

# An .ico is a 6-byte header, a 16-byte entry per image (its length at 8, its
# offset at 12), then the images: all PNGs in ours.
$ico = [IO.File]::ReadAllBytes((Join-Path $assets "icon.ico"))
$count = [BitConverter]::ToUInt16($ico, 4)
$offset = 6 + 16 * $count
$head = [byte[]]::new($offset)
[Array]::Copy($ico, $head, $offset)
$body = [IO.MemoryStream]::new()
for ($i = 0; $i -lt $count; $i++) {
	$entry = 6 + 16 * $i
	$image = [byte[]]::new([BitConverter]::ToUInt32($ico, $entry + 8))
	[Array]::Copy($ico, [BitConverter]::ToUInt32($ico, $entry + 12), $image, 0, $image.Length)
	$marked = Add-DevMark $image
	[BitConverter]::GetBytes([uint32] $marked.Length).CopyTo($head, $entry + 8)
	[BitConverter]::GetBytes([uint32] ($offset + $body.Length)).CopyTo($head, $entry + 12)
	$body.Write($marked, 0, $marked.Length)
}
[IO.File]::WriteAllBytes((Join-Path $assets "icon-dev.ico"), [byte[]] ($head + $body.ToArray()))
