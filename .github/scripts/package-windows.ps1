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

# VC++ runtime: the newest MSVC redist folder of any installed Visual Studio / Build Tools with the
# C++ tools. It must be at least as new as the linker that built qwenlake.exe (the STL the binary
# and the prebuilt ONNX Runtime were compiled against); an older msvcp140.dll can fail at run time.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$crt = & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath |
    ForEach-Object { Get-ChildItem "$_\VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT" -Directory -ErrorAction Ignore } |
    Where-Object { $_.Parent.Parent.Name -match '^\d+(\.\d+)+$' } |
    Sort-Object { [version]$_.Parent.Parent.Name } | Select-Object -Last 1
if (-not $crt) { throw "VC++ redist folder not found (Visual Studio / Build Tools with the C++ workload)" }

# Linker version from the PE optional header (e.g. 14.44) vs the redist's msvcp140.dll (14.44.x).
$exe = [IO.File]::ReadAllBytes((Resolve-Path "$Target/qwenlake.exe"))
$pe = [BitConverter]::ToInt32($exe, 0x3c)
$linker = [version]"$($exe[$pe + 26]).$($exe[$pe + 27])"
$fv = (Get-Item (Join-Path $crt.FullName 'msvcp140.dll')).VersionInfo
$redist = [version]"$($fv.FileMajorPart).$($fv.FileMinorPart)"
if ($redist -lt $linker) {
    throw "VC++ redist $redist ($($crt.FullName)) is older than the linker $linker that built qwenlake.exe; install a newer Visual Studio Build Tools"
}
"VC++ runtime $($fv.FileVersion) from $($crt.FullName) (linker $linker)"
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
