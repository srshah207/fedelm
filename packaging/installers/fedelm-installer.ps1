$ErrorActionPreference = 'Stop'

# Ensure TLS 1.2 is enabled on Windows PowerShell 5.1 before calling GitHub.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

$Repo = if ($env:FEDELM_REPO) { $env:FEDELM_REPO } else { 'srshah207/fedelm' }
$Target = 'x86_64-pc-windows-msvc'
$InstallRoot = if ($env:FEDELM_INSTALL_ROOT) { $env:FEDELM_INSTALL_ROOT } else { Join-Path $env:LOCALAPPDATA 'Programs\fedelm' }
$BinDir = if ($env:FEDELM_INSTALL_DIR) { $env:FEDELM_INSTALL_DIR } else { Join-Path $InstallRoot 'bin' }
$DryRun = ($env:FEDELM_DRY_RUN -eq '1')
$Warnings = New-Object System.Collections.Generic.List[string]

function Add-PathEntry {
    param([string]$RawPath, [string]$Entry)
    $normEntry = $Entry.TrimEnd('\')
    $parts = @($RawPath -split ';' | Where-Object { $_ -ne '' })
    $exists = $false
    foreach ($p in $parts) {
        if ($p.TrimEnd('\').Equals($normEntry, [System.StringComparison]::OrdinalIgnoreCase)) {
            $exists = $true
            break
        }
    }
    if ($exists) { return @{ Changed = $false; Value = ($parts -join ';') } }
    return @{ Changed = $true; Value = ((@($parts) + $normEntry) -join ';') }
}

function Broadcast-EnvChange {
    if (-not ('FedelmNativeMethods' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class FedelmNativeMethods {
    [DllImport("user32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern IntPtr SendMessageTimeoutW(
        IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam,
        uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);
}
'@
    }
    $result = [UIntPtr]::Zero
    $null = [FedelmNativeMethods]::SendMessageTimeoutW(
        [IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$result
    )
}

if ($env:FEDELM_VERSION) {
    $Tag = if ($env:FEDELM_VERSION.StartsWith('v')) { $env:FEDELM_VERSION } else { "v$($env:FEDELM_VERSION)" }
} else {
    $Headers = @{ 'User-Agent' = 'fedelm-installer'; 'Accept' = 'application/vnd.github+json' }
    $Release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers $Headers
    $Tag = $Release.tag_name
}
if (-not $Tag) {
    throw 'Could not determine latest Fedelm release tag.'
}
$Version = $Tag.TrimStart('v')

$Archive = "fedelm-$Tag-$Target.zip"
$Checksum = "$Archive.sha256"
$BaseUrl = "https://github.com/$Repo/releases/download/$Tag"
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("fedelm-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null

try {
    $ArchivePath = Join-Path $TempDir $Archive
    $ChecksumPath = Join-Path $TempDir $Checksum

    Invoke-WebRequest -Uri "$BaseUrl/$Archive" -OutFile $ArchivePath -UseBasicParsing
    Invoke-WebRequest -Uri "$BaseUrl/$Checksum" -OutFile $ChecksumPath -UseBasicParsing

    $ExpectedHash = ((Get-Content -Raw $ChecksumPath).Trim() -split '\s+')[0].ToLowerInvariant()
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

    $DestExe = Join-Path $BinDir 'fedelm.exe'
    $PathNote = 'Skipped (dry run)'
    $IsChildProc = ([Environment]::CommandLine -match '\s-(c|Command)\s')

    if (-not $DryRun) {
        New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
        $StageExe = Join-Path $BinDir ('.fedelm-stage-' + [System.Guid]::NewGuid().ToString('N') + '.exe')
        Copy-Item -Path $Exe.FullName -Destination $StageExe -Force
        try {
            if (Test-Path $DestExe) {
                $BackupExe = Join-Path $BinDir ('.fedelm-old-' + [System.Guid]::NewGuid().ToString('N') + '.exe')
                Move-Item -Path $DestExe -Destination $BackupExe -Force
                try {
                    Move-Item -Path $StageExe -Destination $DestExe -Force
                    Remove-Item -Path $BackupExe -Force -ErrorAction SilentlyContinue
                } catch {
                    Move-Item -Path $BackupExe -Destination $DestExe -Force -ErrorAction SilentlyContinue
                    throw
                }
            } else {
                Move-Item -Path $StageExe -Destination $DestExe -Force
            }
        } catch {
            Remove-Item -Path $StageExe -Force -ErrorAction SilentlyContinue
            throw "Could not replace $DestExe. Close any running Fedelm instance and retry. ($($_.Exception.Message))"
        }

        # 1. Update HKCU\Environment\Path preserving REG_EXPAND_SZ.
        $EnvKey = $null
        try {
            $EnvKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
            if ($null -eq $EnvKey) {
                $Warnings.Add('Could not open HKCU\Environment for writing; add binary folder to PATH manually.')
            } else {
                $RawPath = [string]$EnvKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
                $Updated = Add-PathEntry -RawPath $RawPath -Entry $BinDir
                if ($Updated.Changed) {
                    $EnvKey.SetValue('Path', $Updated.Value, [Microsoft.Win32.RegistryValueKind]::ExpandString)
                }
            }
        } catch {
            $Warnings.Add("Failed to update user PATH registry entry: $($_.Exception.Message)")
        } finally {
            if ($null -ne $EnvKey) { $EnvKey.Dispose() }
        }

        # 2. Update active PowerShell session PATH immediately (deduplicated).
        $NormBin = $BinDir.TrimEnd('\')
        $SessParts = @($env:Path -split ';' | Where-Object {
            $_ -ne '' -and -not $_.TrimEnd('\').Equals($NormBin, [System.StringComparison]::OrdinalIgnoreCase)
        })
        $env:Path = (@($NormBin) + $SessParts) -join ';'

        try {
            Broadcast-EnvChange
        } catch {
            $Warnings.Add("Environment broadcast failed: $($_.Exception.Message)")
        }

        # 3. Register App Paths (enables Win+R -> fedelm).
        $AppPathsKey = $null
        try {
            $AppPathsKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\App Paths\fedelm.exe')
            $AppPathsKey.SetValue('', $DestExe, [Microsoft.Win32.RegistryValueKind]::String)
            $AppPathsKey.SetValue('Path', $BinDir, [Microsoft.Win32.RegistryValueKind]::String)
        } catch {
            $Warnings.Add("Failed to register App Paths entry: $($_.Exception.Message)")
        } finally {
            if ($null -ne $AppPathsKey) { $AppPathsKey.Dispose() }
        }

        # 4. Register Windows Settings -> Installed Apps.
        $UninstKey = $null
        try {
            $ExeSizeKb = [int][math]::Ceiling((Get-Item $DestExe).Length / 1024)
            $UninstCmd = "`"$DestExe`" uninstall --yes"
            $UninstKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Software\Microsoft\Windows\CurrentVersion\Uninstall\Fedelm')
            $UninstKey.SetValue('DisplayName', 'Fedelm', [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('DisplayVersion', $Version, [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('Publisher', 'Fedelm Contributors', [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('DisplayIcon', "$DestExe,0", [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('InstallLocation', $InstallRoot, [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('UninstallString', $UninstCmd, [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('QuietUninstallString', $UninstCmd, [Microsoft.Win32.RegistryValueKind]::String)
            $UninstKey.SetValue('EstimatedSize', $ExeSizeKb, [Microsoft.Win32.RegistryValueKind]::DWord)
            $UninstKey.SetValue('NoModify', 1, [Microsoft.Win32.RegistryValueKind]::DWord)
            $UninstKey.SetValue('NoRepair', 1, [Microsoft.Win32.RegistryValueKind]::DWord)
        } catch {
            $Warnings.Add("Failed to register Installed Apps entry: $($_.Exception.Message)")
        } finally {
            if ($null -ne $UninstKey) { $UninstKey.Dispose() }
        }

        $PathNote = if ($IsChildProc) {
            'Registered in user PATH (open a new terminal to use fedelm)'
        } else {
            'Active in this session (registered in user PATH)'
        }
    }

    Write-Host ''
    Write-Host "  Fedelm $Tag installed."
    Write-Host ''
    Write-Host "  Binary     $DestExe"
    Write-Host '  Checksum   SHA-256 verified'
    Write-Host "  PATH       $PathNote"
    foreach ($w in $Warnings) {
        Write-Host "  Warning    $w" -ForegroundColor Yellow
    }
    Write-Host ''
    if ($IsChildProc) {
        Write-Host "  Open a new terminal, then run 'fedelm' to launch."
    } else {
        Write-Host "  Run 'fedelm' to launch."
    }
    Write-Host ''
} finally {
    Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
}
