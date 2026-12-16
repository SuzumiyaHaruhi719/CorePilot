# CorePilot GPUI Native Release Build Script (Windows x64)
# Builds:
#   1) corepilot_overlay.dll  (injected in-game DX9/11/12/GL OSD DLL)
#   2) corepilot.exe          (pure Rust GPUI Kit + Endfield Spatial UI + CoreRuntime daemon)
#   3) Copies sensord.exe sidecar & applies requireAdministrator + permonitorv2 UAC manifest via mt.exe
# Output lands in: release\CorePilot\
param(
    [string]$TargetDir = (Join-Path $env:TEMP "corepilot-release-target"),
    [string]$OutDir = (Join-Path $PSScriptRoot "..\release\CorePilot"),
    [switch]$SkipManifest
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$env:CARGO_TARGET_DIR = $TargetDir

Write-Host "[1/4] Building injectable overlay DLL (corepilot-overlay)..."
Push-Location $RepoRoot
try {
    cargo build -p corepilot-overlay --release -j 4
    if ($LASTEXITCODE -ne 0) { throw "corepilot-overlay release build failed" }

    Write-Host "[2/4] Building CorePilot GPUI application (corepilot-ui)..."
    cargo build -p corepilot-ui --release -j 4
    if ($LASTEXITCODE -ne 0) { throw "corepilot-ui release build failed" }

    Write-Host "[3/4] Staging portable bundle in $OutDir..."
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

    function Stage-FileSafe([string]$Src, [string]$Dst) {
        if (-not (Test-Path $Src)) { return }
        if (Test-Path $Dst) {
            try {
                Copy-Item -Force $Src $Dst -ErrorAction Stop
                return
            } catch {
                # Running Windows executables can be renamed aside before staging the new binary.
                $old = "$Dst.old"
                Remove-Item -Force $old -ErrorAction SilentlyContinue
                try {
                    Move-Item -Force $Dst $old -ErrorAction Stop
                    Copy-Item -Force $Src $Dst -ErrorAction Stop
                    Write-Host "  (moved running $(Split-Path $Dst -Leaf) -> $(Split-Path $old -Leaf) so new release could stage cleanly)"
                    return
                } catch {
                    # Identical sidecar (e.g. unchanged sensord.exe) can be left running untouched.
                    if ((Get-FileHash $Src).Hash -eq (Get-FileHash $Dst).Hash) {
                        Write-Host "  (kept identical running $(Split-Path $Dst -Leaf))"
                        return
                    }
                    throw
                }
            }
        }
        Copy-Item -Force $Src $Dst
    }

    Stage-FileSafe (Join-Path $TargetDir "release\corepilot.exe") (Join-Path $OutDir "corepilot.exe")
    Stage-FileSafe (Join-Path $TargetDir "release\corepilot_overlay.dll") (Join-Path $OutDir "corepilot_overlay.dll")

    $sensordSrc = Join-Path $RepoRoot "binaries\sensord-x86_64-pc-windows-msvc.exe"
    if (Test-Path $sensordSrc) {
        Stage-FileSafe $sensordSrc (Join-Path $OutDir "sensord.exe")
    } else {
        Write-Warning "sensord binary not found at $sensordSrc"
    }

    if (-not $SkipManifest) {
        $mt = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin" -Recurse -Filter "mt.exe" -ErrorAction SilentlyContinue |
              Where-Object { $_.FullName -like "*\x64\mt.exe" } |
              Sort-Object FullName -Descending |
              Select-Object -First 1
        if ($mt) {
            Write-Host "[4/4] Embedding UAC requireAdministrator + permonitorv2 manifest via $($mt.FullName)..."
            $manifestPath = Join-Path $RepoRoot "crates\corepilot-ui\corepilot.manifest"
            $exeOut = Join-Path $OutDir "corepilot.exe"
            & $mt.FullName -nologo -manifest $manifestPath "-outputresource:$exeOut;#1"
            if ($LASTEXITCODE -ne 0) { throw "mt.exe manifest embed failed" }
        } else {
            Write-Warning "Windows SDK mt.exe not found; skipping UAC manifest override."
        }
    }

    # Ensure Medium Mandatory Level on staged binaries so elevated launches never fail
    # with 0xC0000142 when the repo folder inherits a Low Mandatory Level sandbox label.
    foreach ($f in @("corepilot.exe", "corepilot_overlay.dll", "sensord.exe")) {
        $p = Join-Path $OutDir $f
        if (Test-Path $p) {
            & icacls $p /setintegritylevel Medium 2>&1 | Out-Null
        }
    }

    Write-Host "=== COREPILOT GPUI RELEASE READY ==="
    Get-ChildItem $OutDir | Select-Object Name, @{Name="SizeMB";Expression={[Math]::Round($_.Length/1MB, 2)}}
} finally {
    Pop-Location
}
