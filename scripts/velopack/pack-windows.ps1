[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $WorkDirectory,
    [switch] $Sign,
    [string] $CargoTargetDirectory,
    [string] $PackId = 'ScripturaApp',
    [string] $PackVersion,
    [string] $Binary
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'Pack the installer on Windows x64.'
}
if ($Sign -and ($PackId -ne 'ScripturaApp' -or $PackVersion -or $Binary)) {
    throw '-Sign cannot be combined with -PackId, -PackVersion or -Binary (those are for isolated validation packages).'
}
if ($PackId -notmatch '^[A-Za-z][A-Za-z0-9]*$') { throw 'PackId must be alphanumeric.' }
if (![IO.Path]::IsPathFullyQualified($WorkDirectory)) {
    throw 'Specify an absolute path to an empty work directory.'
}
$work = Get-Item -LiteralPath $WorkDirectory -Force
if (!$work.PSIsContainer -or
    (Get-ChildItem -LiteralPath $work.FullName -Force | Select-Object -First 1)) {
    throw 'The work directory must be an empty, ordinary directory.'
}
for ($folder = $work; $null -ne $folder; $folder = $folder.Parent) {
    if ($folder.Attributes -band [IO.FileAttributes]::ReparsePoint) {
        throw "The work path contains a reparse point: $($folder.FullName)"
    }
}
$vpkVersion = (Invoke-RestMethod 'https://api.nuget.org/v3-flatcontainer/vpk/index.json' -TimeoutSec 30).versions |
    Where-Object { $_ -notmatch '-' } | Select-Object -Last 1
if (!$vpkVersion) {
    throw 'Could not resolve the latest stable vpk version from NuGet.'
}
Write-Host "vpk latest stable: $vpkVersion"
$cargoToml = Get-Content -LiteralPath (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?m)^velopack\s*=\s*\{[^}]*version\s*=\s*"=?([^"]+)"') {
    throw 'Could not read the velopack crate version from Cargo.toml.'
}
if ($Matches[1] -ne $vpkVersion) {
    throw "The velopack crate ($($Matches[1])) and the latest stable vpk ($vpkVersion) differ. Update the velopack crate to the latest stable version (and re-check src/app_update/trust.rs against the new nupkg layout) and re-run."
}
$installedVpk = dotnet tool list --global |
    Select-String -Pattern '^vpk\s+' |
    ForEach-Object { ($_.Line -split '\s+')[1] } |
    Select-Object -First 1
if ($installedVpk -ne $vpkVersion) {
    if ($installedVpk) {
        dotnet tool uninstall --global vpk
    }
    dotnet tool install --global vpk --version $vpkVersion
}
$vpkHelp = (vpk --help 2>&1 | Out-String) -replace "`e\[[0-9;]*m", ''
if ($vpkHelp -notmatch "\bVelopack CLI $([regex]::Escape($vpkVersion))\b") {
    Write-Host $vpkHelp
    throw "Velopack CLI $vpkVersion could not start."
}

$signing = @()
$signerCommonName = 'Open Source Developer Yuichiro Shinozaki'
if ($Sign) {
    . (Join-Path $PSScriptRoot 'Sigilune.Common.ps1')
    $sigilune = Resolve-SigiluneExe
    Connect-Sigilune -SigiluneExe $sigilune
    $signing = @(
        '--signParallel', '1',
        '--signTemplate', "`"$sigilune`" sign --replace {{file}}"
    )
}

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$build = if ($CargoTargetDirectory) {
    if (![IO.Path]::IsPathFullyQualified($CargoTargetDirectory)) { throw 'Specify an absolute path for the Cargo target directory.' }
    $CargoTargetDirectory
} else {
    Join-Path $work.FullName 'target'
}
$payload = Join-Path $work.FullName 'payload'
$packages = Join-Path $work.FullName 'packages'
$temp = Join-Path $work.FullName 'temp'
New-Item -ItemType Directory -Path $payload, $packages, $temp | Out-Null

$previousTemp = $env:TEMP
$previousTmp = $env:TMP
Push-Location -LiteralPath $repo
try {
    $env:TEMP = $temp
    $env:TMP = $temp
    if (!$PackVersion) {
        $metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
        $PackVersion = ($metadata.packages | Where-Object name -eq 'scriptura').version
        if (!$PackVersion) { throw 'Could not read the scriptura version from Cargo.toml.' }
    }
    if ($Binary) {
        if (![IO.Path]::IsPathFullyQualified($Binary) -or !(Test-Path -LiteralPath $Binary -PathType Leaf)) {
            throw 'Binary must be an absolute path to an existing scriptura.exe.'
        }
        Copy-Item -LiteralPath $Binary -Destination (Join-Path $payload 'scriptura.exe')
    } else {
        cargo build --locked --release --target x86_64-pc-windows-msvc --target-dir $build --bin scriptura
        Copy-Item -LiteralPath (Join-Path $build 'x86_64-pc-windows-msvc/release/scriptura.exe') -Destination $payload
    }
    Copy-Item -LiteralPath (Join-Path $repo 'README.md') -Destination $payload
    foreach ($optional in 'LICENSE', 'CHANGELOG.md') {
        $candidate = Join-Path $repo $optional
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { Copy-Item -LiteralPath $candidate -Destination $payload }
    }
    $shortcuts = if ($PackId -eq 'ScripturaApp') { 'StartMenuRoot' } else { 'None' }
    $packOptions = @(
        '--packId', $PackId,
        '--packTitle', 'Scriptura',
        '--packAuthors', 'Kagayoi',
        '--packVersion', $PackVersion,
        '--channel', 'win',
        '--runtime', 'win-x64',
        '--instLocation', 'PerUser',
        '--mainExe', 'scriptura.exe',
        '--packDir', $payload,
        '--outputDir', $packages,
        '--icon', (Join-Path $repo 'assets/icons/scriptura.ico'),
        '--shortcuts', $shortcuts,
        '--noPortable',
        '--delta', 'None'
    )
    vpk pack @packOptions @signing
    $setup = Join-Path $packages "$PackId-win-Setup.exe"
    if (!(Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'Setup executable was not generated.' }
    foreach ($required in @('releases.win.json', "$PackId-$PackVersion-full.nupkg")) {
        if (!(Test-Path -LiteralPath (Join-Path $packages $required) -PathType Leaf)) { throw "Update feed file was not generated: $required" }
    }
    Copy-Item -LiteralPath $setup -Destination (Join-Path $packages "$PackId-$PackVersion-win-Setup.exe")
    if ($Sign) {
        $signature = Get-AuthenticodeSignature -LiteralPath $setup
        if ($signature.Status -ne 'Valid' -or
            $signature.SignerCertificate.Subject -notlike "CN=$signerCommonName*" -or
            !$signature.TimeStamperCertificate) {
            throw 'Setup failed Authenticode verification (signer and timestamp).'
        }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $nupkg = Join-Path $packages "$PackId-$PackVersion-full.nupkg"
    $archive = [IO.Compression.ZipFile]::OpenRead($nupkg)
    try {
        $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
        $main = 0
        $updater = 0
        $squirrels = 0
        $manifests = @()
        $nuspec = $null
        foreach ($entry in $archive.Entries) {
            $name = $entry.FullName
            if ($name -cmatch '[^\x20-\x7E]|[\\:~]' -or
                @(($name -replace '/$') -split '/' | Where-Object { $_ -eq '' -or $_ -match '[. ]$' }).Count) {
                throw "Entry name not allowed: $name"
            }
            $written = $name
            $isExtracted = $name -cmatch 'lib/[^/]*/' -and !$name.EndsWith('/')
            if ($isExtracted) {
                if (!$name.StartsWith('lib/app/', [StringComparison]::Ordinal) -or $name.Substring(8) -cmatch 'lib/[^/]*/') {
                    throw "Entry name not allowed: $name"
                }
                $written = $name.Substring(8)
                if ($written -cmatch '.__symlink$') { throw "Entry name not allowed: $name" }
                if ($written -ieq 'sq.version') { $manifests += $entry }
            }
            if (!$seen.Add("$isExtracted|$written")) { throw "Duplicate entry name: $name" }
            if ($null -eq $nuspec -and $name.EndsWith('.nuspec', [StringComparison]::Ordinal)) { $nuspec = $entry }
            if ($name -ieq 'lib/app/scriptura.exe') { $main++ }
            if ($name -ieq 'lib/app/Squirrel.exe') { $updater++ }
            if ($name -imatch 'squirrel\.exe$') { $squirrels++ }
        }
        if ($main -ne 1 -or $updater -ne 1 -or $squirrels -ne 1) {
            throw 'The full nupkg must contain exactly one lib/app/scriptura.exe and one lib/app/Squirrel.exe.'
        }
        if ($null -eq $nuspec) { throw 'The full nupkg has no manifest.' }
        foreach ($entry in @($nuspec) + $manifests) {
            $reader = [IO.StreamReader]::new($entry.Open())
            try { [xml] $manifest = $reader.ReadToEnd() } finally { $reader.Dispose() }
            $value = @{}
            foreach ($field in 'id', 'mainExe', 'runtimeDependencies', 'title', 'authors', 'shortcutLocations', 'shortcutAumid') {
                $nodes = @($manifest.SelectNodes("//*[local-name()='$field']"))
                if ($nodes.Count -gt 1) { throw "$($entry.FullName) repeats $field." }
                $value[$field] = if ($nodes.Count) { $nodes[0].InnerText } else { '' }
            }
            if ($value.id -cne $PackId -or
                $value.mainExe -cne 'scriptura.exe' -or
                $value.runtimeDependencies -ne '' -or
                $value.title -cnotin '', 'Scriptura', $PackId -or
                $value.authors -cnotin '', 'Kagayoi' -or
                $value.shortcutLocations -cnotin '', 'None', 'StartMenuRoot' -or
                $value.shortcutAumid -cnotin '', "velopack.$PackId") {
                throw "$($entry.FullName) has a value that the app does not allow."
            }
        }
        if ($Sign) {
            $peExtensions = '.exe', '.dll', '.sys', '.ocx', '.cpl', '.scr', '.com', '.drv', '.efi', '.mui', '.node', '.pyd', '.ax', '.acm', '.tsp', '.winmd'
            $verified = 0
            foreach ($entry in @($archive.Entries | Where-Object { !$_.FullName.EndsWith('/') })) {
                $extracted = Join-Path $temp ("verify-{0}.bin" -f [Guid]::NewGuid().ToString('N'))
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $extracted)
                $stream = [IO.File]::OpenRead($extracted)
                try { $isPe = $stream.ReadByte() -eq 0x4D -and $stream.ReadByte() -eq 0x5A } finally { $stream.Dispose() }
                if ($isPe -or [IO.Path]::GetExtension($entry.FullName) -in $peExtensions) {
                    $inner = Get-AuthenticodeSignature -LiteralPath $extracted
                    if ($inner.Status -ne 'Valid' -or $inner.SignerCertificate.Subject -notlike "CN=$signerCommonName*") {
                        throw "$($entry.FullName) inside the full nupkg failed Authenticode verification ($($inner.Status))."
                    }
                    $verified++
                }
                Remove-Item -LiteralPath $extracted -Force
            }
            Write-Host "Verified the signer of $verified executable(s) inside the full nupkg."
        }
    } finally {
        $archive.Dispose()
    }
    Get-FileHash -LiteralPath $setup -Algorithm SHA256
} finally {
    $env:TEMP = $previousTemp
    $env:TMP = $previousTmp
    Pop-Location
}
