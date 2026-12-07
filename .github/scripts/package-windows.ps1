# Packages a release build into qwenlake-<name>-x86_64-windows.zip (+ .sha256) under dist/.
# Used by .github/workflows/release.yml; run it locally the same way after `cargo build --release`:
#   pwsh .github/scripts/package-windows.ps1 -Name v0.1.0
#
# The zip is self-contained on Windows 10/11:
# - qwenlake.exe links the C++ runtime dynamically (the prebuilt ONNX Runtime is built with /MD, so
#   +crt-static does not link), so the VC++ runtime DLLs go next to it (app-local deployment).
# - The prebuilt ONNX Runtime imports DirectML.dll. Its build copies the matching DirectML.dll to
#   target/release; the one in System32 can be older on Windows 10.
param(
    [Parameter(Mandatory)] [string] $Name,
    [string] $Target = 'target/release'
)
$ErrorActionPreference = 'Stop'

$pkg = "qwenlake-$Name-x86_64-windows"
$dir = Join-Path dist $pkg
Remove-Item -Recurse -Force $dir, "dist/$pkg.zip", "dist/$pkg.zip.sha256" -ErrorAction Ignore
New-Item -ItemType Directory -Force $dir | Out-Null

Copy-Item "$Target/qwenlake.exe", "$Target/DirectML.dll", README.md $dir
if (Test-Path LICENSE) { Copy-Item LICENSE $dir }

# VC++ runtime from the newest MSVC redist folder of the installed Visual Studio / Build Tools.
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -products * -latest -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory |
    Where-Object { $_.Parent.Parent.Name -match '^\d+(\.\d+)+$' } |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
if (-not $crt) { throw "VC++ redist folder not found under $vs" }
foreach ($dll in 'msvcp140.dll', 'msvcp140_1.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    Copy-Item (Join-Path $crt.FullName $dll) $dir
}

& "$dir/qwenlake.exe" --version | Tee-Object -FilePath "$dir/VERSION"
if ($LASTEXITCODE) { throw "qwenlake --version failed ($LASTEXITCODE)" }

Compress-Archive -Path $dir -DestinationPath "dist/$pkg.zip"
# Same format as sha256sum, so `sha256sum -c` works too.
$hash = (Get-FileHash "dist/$pkg.zip" -Algorithm SHA256).Hash.ToLower()
Set-Content -Path "dist/$pkg.zip.sha256" -Value "$hash  $pkg.zip" -NoNewline -Encoding ascii
Get-ChildItem dist -Filter "$pkg.zip*" | Select-Object Name, Length
