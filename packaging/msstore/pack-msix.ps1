<#
.SYNOPSIS
    Makes the Microsoft Store package of BitSpring Video for Windows: an unsigned .msix.

.DESCRIPTION
    Takes the folder scripts/release-windows.sh made (the application, the core, our own builds
    of the libraries, the licences), adds the logos in Assets and AppxManifest.xml with its
    fields filled in, indexes the resources (makepri) and packs it (makeappx); both tools are the
    Windows SDK's. Out: target\msstore\BitSpringVideo_<version>.0_x64.msix, for Partner Center,
    which signs it. Name, publisher and version are in identity.json.

    It never installs the package. To try it on a machine of your own, sign a copy with a
    certificate whose subject is the manifest's Publisher, as the msstore workflow does.

    resources.pri: the logos and the pictures of the file types, so that Windows picks the right
    size of each, and every PRI the application carries, merged: a packaged application reads its
    compiled XAML from resources.pri.

.PARAMETER App
    The released folder, when it is not the only one in target\release-windows.
#>
[CmdletBinding()]
param([string] $App)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$out = Join-Path $repo 'target\msstore'
$layout = Join-Path $out 'layout'
$work = Join-Path $out 'work'

$identity = Get-Content -Raw -Encoding UTF8 (Join-Path $PSScriptRoot 'identity.json') | ConvertFrom-Json
foreach ($key in 'name', 'publisher', 'publisherDisplayName', 'version') {
    if (-not $identity.$key) { throw "identity.json has no $key" }
}
# (The Store takes no version that starts with 0, and keeps the fourth part for itself.)
if ($identity.version -notmatch '^[1-9]\d*\.\d+\.\d+$') { throw "The version is '$($identity.version)': want MAJOR.MINOR.PATCH, MAJOR from 1" }
$version = "$($identity.version).0"
if (-not $identity.reserved) { Write-Warning "The name '$($identity.name)' is a stand-in: Partner Center will refuse this package (see identity.json)" }

if (-not $App) {
    $made = @(Get-ChildItem (Join-Path $repo 'target\release-windows') -Directory -Filter 'BitSpring-Video-*-windows-x64' -ErrorAction SilentlyContinue)
    if ($made.Count -ne 1) { throw "There are $($made.Count) released folders in target\release-windows: run scripts/release-windows.sh, or name one with -App" }
    $App = $made[0].FullName
}
foreach ($needed in 'BitSpringVideo.exe', 'BitSpringVideo.pri', 'bitspring_video_core.dll', 'Microsoft.WindowsAppRuntime.dll', 'Licenses.txt', 'Licenses-Rust.html') {
    if (-not (Test-Path (Join-Path $App $needed))) { throw "$App has no $needed" }
}

# The newest Windows SDK's tools.
function Find-SdkTool([string] $name) {
    $bin = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $tool = Get-ChildItem $bin -Directory -Filter '10.*' -ErrorAction SilentlyContinue |
        Sort-Object { [version] $_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName "x64\$name" } |
        Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $tool) { throw "No $name under ${bin}: install the Windows SDK" }
    $tool
}
function Invoke-Tool([string] $tool, [string[]] $arguments) {
    $ErrorActionPreference = 'Continue'
    $said = & $tool @arguments 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) {
        # (makepri speaks UTF-16 to a pipe.)
        throw "$(Split-Path -Leaf $tool) failed (exit code $LASTEXITCODE):`n$($said -replace "`0", '')"
    }
}

foreach ($folder in $layout, $work) { if (Test-Path $folder) { Remove-Item -Recurse -Force $folder } }
New-Item -ItemType Directory -Force $out, $work | Out-Null
Copy-Item -Recurse $App $layout
# The bare player is for trying things out on the command line, and nothing in the application
# starts it.
Remove-Item (Join-Path $layout 'bitspring-video.exe') -ErrorAction SilentlyContinue
Copy-Item (Join-Path $PSScriptRoot 'Assets\*.png') (Join-Path $layout 'Assets') -Force
$pictures = @(Get-ChildItem (Join-Path $PSScriptRoot 'Assets') -Filter '*.png' | ForEach-Object { $_.Name })

# The pictures of the file types as the package wants them: a PNG for each size in the .ico.
Add-Type -AssemblyName System.Drawing
foreach ($ico in Get-ChildItem (Join-Path $layout 'Assets') -Filter 'Document*.ico') {
    $bytes = [IO.File]::ReadAllBytes($ico.FullName)
    for ($i = 0; $i -lt [BitConverter]::ToUInt16($bytes, 4); $i++) {
        $entry = 6 + 16 * $i
        $size = if ($bytes[$entry]) { [int] $bytes[$entry] } else { 256 }
        $name = "$($ico.BaseName).targetsize-$size.png"
        $path = Join-Path $layout "Assets\$name"
        if ($size -eq 256) {
            # Kept as a PNG inside the .ico already.
            $length = [BitConverter]::ToInt32($bytes, $entry + 8)
            $start = [BitConverter]::ToInt32($bytes, $entry + 12)
            if ($bytes[$start] -ne 0x89) { throw "$($ico.Name): its largest picture is no PNG" }
            [IO.File]::WriteAllBytes($path, [byte[]] $bytes[$start..($start + $length - 1)])
            Copy-Item $path (Join-Path $layout "Assets\$($ico.BaseName).png")
            $pictures += "$($ico.BaseName).png"
        } else {
            $icon = New-Object System.Drawing.Icon $ico.FullName, $size, $size
            $bitmap = $icon.ToBitmap()
            $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
            $bitmap.Dispose()
            $icon.Dispose()
        }
        $pictures += $name
    }
}

# The Windows App SDK's classes: from the manifest the build made for the .exe, those of each
# DLL that is in the package.
$sdkManifest = @(Get-ChildItem (Join-Path $repo 'windows\BitSpringVideo\obj') -Recurse -Filter 'WindowsAppSDK.manifest' |
    Where-Object { $_.FullName -match '\\x64\\Release\\' })
if ($sdkManifest.Count -ne 1) { throw "There are $($sdkManifest.Count) WindowsAppSDK.manifest files of a Release build: want one" }
$sdk = [xml](Get-Content -Raw $sdkManifest[0].FullName)
$servers = foreach ($file in $sdk.assembly.ChildNodes | Where-Object { $_.LocalName -eq 'file' }) {
    if (-not (Test-Path (Join-Path $layout $file.name))) { continue }
    $classes = @($file.ChildNodes | Where-Object { $_.LocalName -eq 'activatableClass' } | ForEach-Object {
        "        <ActivatableClass ActivatableClassId=`"$($_.name)`" ThreadingModel=`"$($_.threadingModel)`" />"
    })
    if ($classes.Count -eq 0) { continue }
    @(
        '    <Extension Category="windows.activatableClass.inProcessServer">'
        '      <InProcessServer>'
        "        <Path>$($file.name)</Path>"
        $classes
        '      </InProcessServer>'
        '    </Extension>'
    ) -join "`r`n"
}
if (-not $servers) { throw "$($sdkManifest[0].FullName) names no classes" }

$escape = { param($s) [Security.SecurityElement]::Escape($s) }
$manifest = (Get-Content -Raw -Encoding UTF8 (Join-Path $PSScriptRoot 'AppxManifest.xml')) -replace '<!--[\s\S]*?-->\s*', ''
$manifest = $manifest.Replace('{{IDENTITY_NAME}}', (& $escape $identity.name)).
    Replace('{{PUBLISHER}}', (& $escape $identity.publisher)).
    Replace('{{PUBLISHER_DISPLAY_NAME}}', (& $escape $identity.publisherDisplayName)).
    Replace('{{VERSION}}', $version).
    Replace('{{SDK_CLASSES}}', ($servers -join "`r`n"))
if ($manifest.Contains('{{')) { throw 'AppxManifest.xml has a field this script does not fill' }
[IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, (New-Object Text.UTF8Encoding $false))

# resources.pri: the pictures by name (RESFILES) and the application's PRIs, merged.
$list = 'pictures.resfiles'
[IO.File]::WriteAllLines((Join-Path $layout $list), [string[]]($pictures | ForEach-Object { "Assets\$_" }))
$default = @'
    <default>
      <qualifier name="Language" value="en-US"/>
      <qualifier name="Contrast" value="standard"/>
      <qualifier name="Scale" value="100"/>
      <qualifier name="HomeRegion" value="001"/>
      <qualifier name="TargetSize" value="256"/>
      <qualifier name="LayoutDirection" value="LTR"/>
      <qualifier name="Theme" value="dark"/>
      <qualifier name="AlternateForm" value=""/>
      <qualifier name="DXFeatureLevel" value="DX9"/>
      <qualifier name="Configuration" value=""/>
      <qualifier name="DeviceFamily" value="Universal"/>
      <qualifier name="Custom" value=""/>
    </default>
'@
$indexes = @("  <index root=`"\`" startIndexAt=`"$list`">`r`n$default`r`n    <indexer-config type=`"RESFILES`" qualifierDelimiter=`".`"/>`r`n  </index>")
foreach ($pri in Get-ChildItem $layout -Filter '*.pri' -File) {
    $indexes += "  <index root=`"\`" startIndexAt=`"$($pri.Name)`">`r`n$default`r`n    <indexer-config type=`"PRI`"/>`r`n  </index>"
}
$priConfig = Join-Path $work 'priconfig.xml'
$config = "<?xml version=`"1.0`" encoding=`"UTF-8`"?>`r`n<resources targetOsVersion=`"10.0.0`" majorVersion=`"1`">`r`n$($indexes -join "`r`n")`r`n</resources>`r`n"
[IO.File]::WriteAllText($priConfig, $config, (New-Object Text.UTF8Encoding $false))

$makepri = Find-SdkTool 'makepri.exe'
$makeappx = Find-SdkTool 'makeappx.exe'
Write-Host '==> makepri'
$pri = Join-Path $work 'resources.pri'
Invoke-Tool $makepri @('new', '/pr', $layout, '/cf', $priConfig, '/mn', (Join-Path $layout 'AppxManifest.xml'), '/of', $pri, '/o')
Copy-Item $pri (Join-Path $layout 'resources.pri') -Force
Remove-Item (Join-Path $layout $list)

$msix = Join-Path $out "BitSpringVideo_${version}_x64.msix"
Write-Host '==> makeappx'
Invoke-Tool $makeappx @('pack', '/d', $layout, '/p', $msix, '/o')
Write-Host ("==> The package: {0} ({1:N1} MB; unsigned, for Partner Center)" -f $msix, ((Get-Item $msix).Length / 1MB))
