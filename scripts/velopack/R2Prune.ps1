#requires -Version 7.2
# publish-r2.ps1 が配信の成功後に呼ぶ旧版清掃。バケット直下の版付き成果物を、最新の 2 版（現行版と直前の 1 版）
# だけ残して削除する。固定名（Setup・AppImage・manifest）と、いずれかの manifest が参照するファイルは
# 版にかかわらず消さない。manifest を取得できない・形式が不正・参照先が欠けているときは何も消さない（安全側）。
# 一覧は署名に query を要さない `GET /<bucket>`（1000 件まで）を使い、切り詰められたら清掃しない。

# 純粋関数: manifest 1 件が参照するファイル名の一覧を返す。形式が不正なら throw する。
function Get-R2ManifestReferences {
    param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][AllowEmptyString()][string]$Text)
    $names = [Collections.Generic.List[string]]::new()
    if ($Name -like 'releases.*.json') {
        $document = $Text | ConvertFrom-Json -ErrorAction Stop
        $assets = @($document.Assets)
        if ($assets.Count -eq 0) { throw "Manifest has no assets: $Name" }
        foreach ($asset in $assets) { $names.Add([string]$asset.FileName) }
    } elseif ($Name -like 'assets.*.json') {
        $items = @($Text | ConvertFrom-Json -ErrorAction Stop)
        if ($items.Count -eq 0) { throw "Manifest has no assets: $Name" }
        foreach ($item in $items) { $names.Add([string]$item.RelativeFileName) }
    } elseif ($Name -like 'RELEASES*') {
        $lines = @($Text.TrimStart([char]0xFEFF) -split '\r?\n' | Where-Object { $_.Trim() })
        if ($lines.Count -eq 0) { throw "Manifest has no entries: $Name" }
        foreach ($line in $lines) {
            if ($line -notmatch '^\s*[0-9A-Fa-f]{40}\s+(\S+)\s+\d+\s*$') { throw "Manifest line is malformed: $Name" }
            $names.Add($Matches[1])
        }
    } else { throw "Not a manifest: $Name" }
    foreach ($entry in $names) {
        if ([string]::IsNullOrWhiteSpace($entry) -or $entry -match '[\\/]') { throw "Manifest entry is malformed: $Name" }
    }
    return , $names.ToArray()
}

# 純粋関数: 削除する鍵と残す版を決める。Keys はバケット直下の全鍵、Referenced は manifest が参照する全ファイル名。
function Get-R2PrunePlan {
    param([Parameter(Mandatory)][string]$PackId, [Parameter(Mandatory)][string[]]$Keys,
        [Parameter(Mandatory)][string[]]$Referenced, [int]$KeepVersions = 2)
    $pattern = '^' + [regex]::Escape($PackId) + '-(\d+\.\d+\.\d+)-'
    $byVersion = @{}
    foreach ($key in $Keys) {
        if ($key -match $pattern) {
            $version = $Matches[1]
            if (-not $byVersion.ContainsKey($version)) { $byVersion[$version] = [Collections.Generic.List[string]]::new() }
            $byVersion[$version].Add($key)
        }
    }
    $ordered = @($byVersion.Keys | Sort-Object { [version]$_ } -Descending)
    $kept = @($ordered | Select-Object -First $KeepVersions)
    $protected = [Collections.Generic.HashSet[string]]::new([string[]]$Referenced, [StringComparer]::Ordinal)
    $delete = [Collections.Generic.List[string]]::new()
    foreach ($version in $ordered) {
        if ($kept -contains $version) { continue }
        foreach ($key in $byVersion[$version]) { if (-not $protected.Contains($key)) { $delete.Add($key) } }
    }
    return [pscustomobject]@{ KeptVersions = $kept; Delete = $delete.ToArray() }
}

function Invoke-R2Prune {
    [CmdletBinding()]
    param([Parameter(Mandatory)][string]$AccountId, [Parameter(Mandatory)][string]$Bucket,
        [Parameter(Mandatory)][string]$PackId, [Parameter(Mandatory)][string]$Channel,
        [Parameter(Mandatory)][string[]]$PublishedFileNames,
        [string]$ApiToken, [string]$AccessKeyId, [string]$SecretAccessKey, [switch]$PlanOnly)
    $client = New-R2DistributionClient
    try {
        $credentials = Get-R2DistributionCredentials -Client $client -AccountId $AccountId -ApiToken $ApiToken `
            -AccessKeyId $AccessKeyId -SecretAccessKey $SecretAccessKey
        $emptyHash = [Kagayoi.R2.Transfer]::EmptyHash
        $send = {
            param([string]$Method, [string]$Path)
            $uri = [uri]"https://$AccountId.r2.cloudflarestorage.com$Path"
            $request = New-R2DistributionRequest -Method $Method -Uri $uri -CanonicalPath $Path -PayloadHash $emptyHash -Credentials $credentials
            try { return Send-R2DistributionRequest -Client $client -Request $request -Phase 'prune' } finally { $request.Dispose() }
        }

        $response = & $send 'GET' "/$Bucket"
        try {
            if ([int]$response.StatusCode -ne 200) { Stop-R2Distribution 'prune' 'http-rejected' ([int]$response.StatusCode) }
            $listing = [xml]$response.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        } finally { $response.Dispose() }
        $result = $listing.ListBucketResult
        if ($null -eq $result -or "$($result.IsTruncated)" -ne 'false') { Stop-R2Distribution 'prune' 'listing-incomplete' }
        $keys = @($result.Contents | ForEach-Object { [string]$_.Key })
        if ($keys.Count -eq 0) { Stop-R2Distribution 'prune' 'listing-empty' }

        $referenced = [Collections.Generic.List[string]]::new()
        $manifestCount = 0
        $ownManifest = "releases.$Channel.json"
        $ownReferences = @()
        foreach ($name in $keys | Where-Object { $_ -match '^(releases\..+\.json|assets\..+\.json|RELEASES(-.+)?)$' }) {
            $manifest = & $send 'GET' "/$Bucket/$([uri]::EscapeDataString($name))"
            try {
                if ([int]$manifest.StatusCode -ne 200) { Stop-R2Distribution 'prune' 'manifest-unreadable' ([int]$manifest.StatusCode) }
                $text = $manifest.Content.ReadAsStringAsync().GetAwaiter().GetResult()
            } finally { $manifest.Dispose() }
            [string[]]$names = Get-R2ManifestReferences -Name $name -Text $text
            if ($name -eq $ownManifest) { $ownReferences = $names }
            $referenced.AddRange([string[]]$names)
            $manifestCount++
        }
        # 今回置いた manifest が今回のファイルを指し、manifest が指す全ファイルが存在しなければ清掃しない。
        foreach ($name in $PublishedFileNames) { if ($ownReferences -notcontains $name) { Stop-R2Distribution 'prune' 'manifest-mismatch' } }
        foreach ($name in $referenced) { if ($keys -notcontains $name) { Stop-R2Distribution 'prune' 'referenced-missing' } }

        $plan = Get-R2PrunePlan -PackId $PackId -Keys $keys -Referenced $referenced.ToArray()
        Write-Host "  prune: keep versions $($plan.KeptVersions -join ', '); $($plan.Delete.Count) old object(s) to delete ($manifestCount manifest(s) checked)"
        foreach ($key in $plan.Delete) {
            if ($PlanOnly) { Write-Host "  would delete $key"; continue }
            $deleted = & $send 'DELETE' "/$Bucket/$([uri]::EscapeDataString($key))"
            try {
                if ([int]$deleted.StatusCode -ne 204 -and [int]$deleted.StatusCode -ne 200) { Stop-R2Distribution 'prune' 'http-rejected' ([int]$deleted.StatusCode) }
            } finally { $deleted.Dispose() }
            Write-Host "  deleted $key"
        }
    } finally { $client.Dispose() }
}
