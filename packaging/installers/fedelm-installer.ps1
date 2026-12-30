$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$Repo = if ($env:FEDELM_REPO) { $env:FEDELM_REPO } else { 'srshah207/fedelm' }
$Target = 'x86_64-pc-windows-msvc'
$InstallDir = if ($env:FEDELM_INSTALL_DIR) { $env:FEDELM_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\fedelm\bin' }

if ($env:FEDELM_VERSION) {
    $Tag = if ($env:FEDELM_VERSION.StartsWith('v')) { $env:FEDELM_VERSION } else { "v$($env:FEDELM_VERSION)" }
} else {
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ 'User-Agent' = 'fedelm-installer'; 'Accept' = 'application/vnd.github+json' }
    $Tag = $Release.tag_name
}

if (-not $Tag) {
    throw 'Could not determine latest Fedelm release tag.'
}

$Archive = "fedelm-$Tag-$Target.zip"
$Checksum = "$Archive.sha256"
$BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("fedelm-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $ArchivePath = Join-Path $TempDir $Archive
    $ChecksumPath = Join-Path $TempDir $Checksum

    Write-Host "Downloading Fedelm $Tag ($Target)..."
    Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ArchivePath -UseBasicParsing
    Invoke-WebRequest -Uri "$BaseUrl/$Checksum" -OutFile $ChecksumPath -UseBasicParsing

    $ExpectedLine = (Get-Content -Raw $ChecksumPath).Trim()
    $ExpectedHash = ($ExpectedLine -split '\s+')[0].ToLowerInvariant()
    if ($ExpectedHash -notmatch '^[0-9a-f]{64}$') {
        throw "Invalid SHA-256 checksum manifest for $Archive."
    }

    $ActualHash = (Get-FileHash -Path $ArchivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($ActualHash -ne $ExpectedHash) {
        throw "SHA-256 verification failed for $Archive (expected $ExpectedHash, got $ActualHash)."
    }

    $ExtractDir = Join-Path $TempDir 'extract'
    Expand-Archive -Path $ArchivePath -DestinationPath $ExtractDir -Force
    $Exe = Get-ChildItem -Path $ExtractDir -Filter 'fedelm.exe' -Recurse | Select-Object -First 1
    if (-not $Exe) {
        throw "Archive $Archive did not contain fedelm.exe."
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $DestExe = Join-Path $InstallDir 'fedelm.exe'
    Copy-Item -Path $Exe.FullName -Destination $DestExe -Force

    $UserPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $UserPath) { $UserPath = '' }
    $Parts = $UserPath -split ';' | Where-Object { $_ -ne '' }
    if ($Parts -notcontains $InstallDir) {
        $NewPath = (@($Parts) + $InstallDir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $NewPath, 'User')
        $env:Path = "$env:Path;$InstallDir"
        Write-Host "Added $InstallDir to your user PATH (open a new terminal to use 'fedelm')."
    }

    Write-Host "Installed Fedelm $Tag to $DestExe (SHA-256 verified)."
    Write-Host "Try it now: & `"$DestExe`" --demo"
} finally {
    Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
}
