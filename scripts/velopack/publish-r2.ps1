[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string] $PackagesDirectory,
    [string] $Channel = 'win',
    [string] $PackId = 'ScripturaApp',
    [switch] $DryRun
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Bucket = 'scriptura-updates'
$BaseUrl = 'https://scriptura-updates.kagayoi.com'
$AccountId = if ($env:CLOUDFLARE_ACCOUNT_ID) { $env:CLOUDFLARE_ACCOUNT_ID } else { '10901bfadbf1005164774a7350082985' }
$SecretsPath = 'D:\Dev\Secret\secrets.json'

if (![IO.Path]::IsPathFullyQualified($PackagesDirectory)) { throw 'Specify an absolute path to the packages directory.' }
if ($Channel -notmatch '^[a-z0-9-]+$') { throw 'Channel must be lowercase alphanumeric (and hyphens).' }
$packagesRoot = Get-Item -LiteralPath $PackagesDirectory -Force
if (!$packagesRoot.PSIsContainer) { throw 'The packages path must be a directory.' }
$files = @(Get-ChildItem -LiteralPath $packagesRoot.FullName -File -Force)
foreach ($required in "releases.$Channel.json") {
    if ($files.Name -notcontains $required) { throw "Missing required file: $required" }
}
if (!($files | Where-Object { $_.Name -like "$PackId-*full.nupkg" })) { throw 'Missing the full nupkg.' }

function Get-Order([IO.FileInfo]$File) {
    if ($File.Name -like 'releases.*.json') { return 3 }
    if ($File.Name -like 'RELEASES*') { return 2 }
    if ($File.Name -like 'assets.*.json') { return 1 }
    return 0
}
function Test-Immutable([IO.FileInfo]$File) {
    return $File.Extension -eq '.nupkg' -or $File.Name -match '\d+\.\d+\.\d+'
}
$ordered = @($files | Sort-Object @{ Expression = { Get-Order $_ } }, Name)
if ($DryRun) {
    foreach ($file in $ordered) {
        $kind = if (Test-Immutable $file) { 'immutable' } else { 'replace' }
        Write-Host ("{0,-10} {1}{2}" -f $kind, '', $file.Name)
    }
    return
}

. (Join-Path $PSScriptRoot 'R2Distribution.Common.ps1')
$accessKey = $env:R2_RELEASE_ACCESS_KEY_ID
$secretKey = $env:R2_RELEASE_SECRET_ACCESS_KEY
$apiToken = $env:CLOUDFLARE_API_TOKEN
if (-not (($accessKey -and $secretKey) -or $apiToken)) {
    if (-not (Test-Path -LiteralPath $SecretsPath)) { throw 'No R2 credentials are set and the local secrets file was not found.' }
    $secrets = Get-Content -LiteralPath $SecretsPath -Raw | ConvertFrom-Json
    if (-not $secrets.cloudflare.api_token) { throw 'secrets.json has no cloudflare.api_token.' }
    $apiToken = $secrets.cloudflare.api_token
}

foreach ($file in $ordered) {
    $immutable = Test-Immutable $file
    $cacheControl = if ($immutable) { 'public, max-age=31536000, immutable' } else { 'no-cache, must-revalidate' }
    $contentType = switch ($file.Extension.ToLowerInvariant()) {
        '.json' { 'application/json'; break }
        '.exe' { 'application/vnd.microsoft.portable-executable'; break }
        default { if ($file.Name -like 'RELEASES*') { 'text/plain; charset=utf-8' } else { 'application/octet-stream' } }
    }
    Write-Host "  upload $($file.Name)"
    $arguments = @{
        AccountId = $AccountId; Bucket = $Bucket; FilePath = $file.FullName; Key = $file.Name
        ContentType = $contentType; CacheControl = $cacheControl; Immutable = $immutable
    }
    if ($accessKey -and $secretKey) {
        $arguments.AccessKeyId = $accessKey
        $arguments.SecretAccessKey = $secretKey
    } else {
        $arguments.ApiToken = $apiToken
    }
    $null = Publish-R2Object @arguments
}
Write-Host "Published to $BaseUrl/"

try {
    . (Join-Path $PSScriptRoot 'R2Prune.ps1')
    $localManifest = Get-Content -LiteralPath (Join-Path $packagesRoot.FullName "releases.$Channel.json") -Raw
    $pruneArguments = @{
        AccountId = $AccountId; Bucket = $Bucket; PackId = $PackId; Channel = $Channel
        PublishedFileNames = [string[]](Get-R2ManifestReferences -Name "releases.$Channel.json" -Text $localManifest)
    }
    if ($accessKey -and $secretKey) {
        $pruneArguments.AccessKeyId = $accessKey
        $pruneArguments.SecretAccessKey = $secretKey
    } else {
        $pruneArguments.ApiToken = $apiToken
    }
    Invoke-R2Prune @pruneArguments
} catch {
    Write-Host "::warning::Old-version cleanup was skipped: $($_.Exception.Message)"
}
