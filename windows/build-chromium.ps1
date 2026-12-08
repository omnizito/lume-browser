[CmdletBinding()]
param(
    [switch]$DebugBuild,
    [string]$OutputDirectory,
    [string]$MakeNsis
)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
if (!$OutputDirectory) {
    $OutputDirectory = Join-Path $root 'dist/Lume-Chromium-Windows-x64'
}

Push-Location $root
try {
    $arguments = @('build', '--locked', '--lib', '--target', 'x86_64-pc-windows-msvc', '--features', 'embedded-chromium', '--message-format=json-render-diagnostics')
    if (!$DebugBuild) { $arguments += '--release' }
    $messages = & cargo @arguments | ForEach-Object { ConvertFrom-Json $_ }
    if ($LASTEXITCODE) { throw 'Lume failed to build.' }

    $dll = $messages | Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'lume' } |
        ForEach-Object { $_.filenames } | Where-Object { (Split-Path $_ -Leaf) -eq 'lume.dll' } | Select-Object -First 1
    $runtime = $messages | Where-Object { $_.reason -eq 'build-script-executed' -and $_.package_id -match '#cef-dll-sys@' } |
        ForEach-Object { $_.linked_paths } | Where-Object { $_ -like 'native=*' } |
        ForEach-Object { $_.Substring(7) } | Where-Object { Test-Path (Join-Path $_ 'bootstrap.exe') } | Select-Object -First 1
    if (!$dll -or !$runtime) { throw 'Could not locate Lume or the Chromium runtime.' }
    $destination = New-Item -ItemType Directory -Force $OutputDirectory
    $files = @(
        'libcef.dll', 'chrome_elf.dll', 'd3dcompiler_47.dll', 'dxcompiler.dll',
        'vk_swiftshader.dll', 'vulkan-1.dll', 'vk_swiftshader_icd.json', 'icudtl.dat',
        'v8_context_snapshot.bin', 'chrome_100_percent.pak', 'chrome_200_percent.pak', 'resources.pak',
        'CREDITS.html', 'locales'
    )
    foreach ($file in $files) {
        Copy-Item -LiteralPath (Join-Path $runtime $file) -Destination $destination.FullName -Recurse -Force
    }
    Copy-Item -LiteralPath $dll -Destination $destination.FullName -Force
    Copy-Item -LiteralPath (Join-Path $runtime 'bootstrap.exe') -Destination (Join-Path $destination.FullName 'Lume.exe') -Force
    Copy-Item -LiteralPath 'assets/CEF-LICENSE.txt' -Destination $destination.FullName -Force

    if ($MakeNsis) {
        $installer = Join-Path $root 'dist/Lume-Chromium-Windows-x64-Setup.exe'
        & $MakeNsis '-DAPP_ID=LumeChromium' "-DLUME_CHROMIUM_FILES=$($destination.FullName)" "-DLUME_OUTPUT=$installer" windows/lume.nsi
        if ($LASTEXITCODE) { throw 'NSIS failed to build the installer.' }
        Write-Output $installer
    }
    Write-Output $destination.FullName
} finally {
    Pop-Location
}
