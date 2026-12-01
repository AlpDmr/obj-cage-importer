# Builds the plugin into dist\<id>\, the package folder, and dist\<id>.zip, the file you install
# and release. The zip holds the package without its tests. <id> is plugin.json's "id".
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$id = (Get-Content plugin.json -Raw | ConvertFrom-Json).id
if (-not $id) { throw 'plugin.json has no "id"' }

cargo build --release --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$package = Join-Path dist $id
Remove-Item -Recurse -Force $package, "$package.zip" -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $package | Out-Null
wasm-tools component new target/wasm32-unknown-unknown/release/plugin.wasm -o (Join-Path $package plugin.wasm)
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item plugin.json $package
Copy-Item -Recurse tests $package
# Files plugin.json refers to, such as icons, go in assets\ and ship in the zip.
if (Test-Path assets) { Copy-Item -Recurse assets $package }

# The zip's paths use `/`, which SolidCraft requires. Compress-Archive in Windows PowerShell 5.1
# writes `\` for files in folders, such as assets\icon.svg, so the zip is written here instead.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$root = (Resolve-Path $package).Path
$zip = [System.IO.Compression.ZipFile]::Open((Join-Path (Resolve-Path dist).Path "$id.zip"), 'Create')
try {
    Get-ChildItem $root -Recurse -File | ForEach-Object {
        $name = $_.FullName.Substring($root.Length + 1).Replace('\', '/')
        if (-not $name.StartsWith('tests/')) {
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, $name, 'Optimal')
        }
    }
} finally {
    $zip.Dispose()
}

Write-Output "Built $package\ and $package.zip"
