# Stops the currently running elevated CorePilot instance, updates release\portable,
# and launches the freshly built GPUI Endfield CorePilot release binary (which also
# auto-repairs the CorePilotAutostart scheduled task to point at the new executable).
param(
    [string]$BundleDir = (Join-Path $PSScriptRoot "..\release\CorePilot"),
    [switch]$Elevated
)

$ErrorActionPreference = "Stop"
$BundleDir = (Resolve-Path $BundleDir).Path
$NewExe = Join-Path $BundleDir "corepilot.exe"
if (-not (Test-Path $NewExe)) {
    throw "New release binary not found at $NewExe — run scripts\build-release.ps1 first."
}

# Ensure Medium Mandatory Level so Windows never rejects elevated execution with 0xC0000142
# when the repository folder carries an inherited Low Mandatory Level sandbox label.
foreach ($f in @("corepilot.exe", "corepilot_overlay.dll", "sensord.exe")) {
    $p = Join-Path $BundleDir $f
    if (Test-Path $p) {
        & icacls $p /setintegritylevel Medium 2>&1 | Out-Null
    }
}

# Sync release\portable alongside release\CorePilot
$PortableDir = Join-Path (Split-Path $BundleDir -Parent) "portable"
if (Test-Path $PortableDir) {
    foreach ($f in @("corepilot.exe", "corepilot_overlay.dll", "sensord.exe")) {
        $src = Join-Path $BundleDir $f
        $dst = Join-Path $PortableDir $f
        if (Test-Path $src) {
            Copy-Item -Force $src $dst -ErrorAction SilentlyContinue
            & icacls $dst /setintegritylevel Medium 2>&1 | Out-Null
        }
    }
}

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator
)

$existing = Get-Process -Name "corepilot","sensord" -ErrorAction SilentlyContinue
if (-not $isAdmin -and -not $Elevated) {
    if ($existing) {
        Write-Host "Requesting elevation (UAC) to stop old elevated CorePilot and launch new GPUI CorePilot..."
        Start-Process powershell.exe -Verb RunAs -ArgumentList @(
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-File", "`"$PSCommandPath`"",
            "-BundleDir", "`"$BundleDir`"",
            "-Elevated"
        ) -Wait
    } else {
        Write-Host "Launching new GPUI Endfield CorePilot from $NewExe (UAC prompt from exe manifest)..."
        Start-Process -FilePath $NewExe -WorkingDirectory $BundleDir
    }
    exit 0
}

Write-Host "Stopping existing CorePilot & sensord..."
Get-Process -Name "corepilot" -ErrorAction SilentlyContinue | ForEach-Object {
    try { $_.CloseMainWindow() | Out-Null } catch {}
}
Start-Sleep -Milliseconds 600
Get-Process -Name "corepilot","sensord" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500

Write-Host "Launching new GPUI Endfield CorePilot from $NewExe..."
Start-Process -FilePath $NewExe -WorkingDirectory $BundleDir
Start-Sleep -Milliseconds 1500
Get-Process -Name "corepilot","sensord" -ErrorAction SilentlyContinue |
    Select-Object Name, Id, @{Name="RAM_MB";Expression={[Math]::Round($_.WorkingSet64/1MB,1)}}, Path |
    Format-Table -AutoSize
