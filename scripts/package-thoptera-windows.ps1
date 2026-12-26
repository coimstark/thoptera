param(
    [string]$Target = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistDir = Join-Path $RootDir "dist"
$BinName = "thoptera.exe"

$TargetDirJson = & cargo metadata --manifest-path (Join-Path $RootDir "Cargo.toml") --format-version 1 --no-deps --offline | Out-String
$Metadata = $TargetDirJson | ConvertFrom-Json
$TargetDir = $Metadata.target_directory
$Version = ($Metadata.packages | Where-Object name -eq "thoptera-desktop").version

if ($Target -ne "") {
    $BinSrc = Join-Path $TargetDir "$Target\release\$BinName"
    $Arch = ($Target -split "-")[0]
} else {
    $BinSrc = Join-Path $TargetDir "release\$BinName"
    $Arch = $env:PROCESSOR_ARCHITECTURE.ToLowerInvariant()
    if ($Arch -eq "amd64") { $Arch = "x86_64" }
}

# Cargo decides what is out of date; an existing binary may be from older sources.
if (-not $SkipBuild) {
    $BuildArgs = @("build", "--release", "-p", "thoptera-desktop", "--locked")
    if ($Target -ne "") {
        $BuildArgs += @("--target", $Target)
    }
    Push-Location $RootDir
    try {
        & cargo @BuildArgs
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $BinSrc)) {
    throw "Release binary missing at $BinSrc"
}

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
$StageName = "thoptera-$Version-windows-$Arch"
$StageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("thoptera-stage-" + [System.Guid]::NewGuid().ToString("N"))
$StageDir = Join-Path $StageRoot $StageName
$NoticesDir = Join-Path $StageDir "notices"
New-Item -ItemType Directory -Force -Path $StageDir, $NoticesDir | Out-Null

Copy-Item -Path $BinSrc -Destination (Join-Path $StageDir $BinName) -Force
# Apache-2.0 requires both files to accompany the binary.
Copy-Item -Path (Join-Path $RootDir "LICENSE"), (Join-Path $RootDir "NOTICE") -Destination $NoticesDir -Force
Copy-Item -Path (Join-Path $RootDir "apps/native-desktop/assets/icons/fluent/LICENSE") -Destination (Join-Path $NoticesDir "LICENSE-fluent-icons") -Force
$LicenseTarget = if ($Target -ne "") { $Target } else { "$Arch-pc-windows-msvc" }
& python (Join-Path $RootDir "scripts/third-party-licenses.py") --target $LicenseTarget (Join-Path $NoticesDir "THIRD-PARTY-LICENSES.txt")
if ($LASTEXITCODE -ne 0) {
    throw "collecting third-party licences failed with exit code $LASTEXITCODE"
}

$ZipPath = Join-Path $DistDir "$StageName.zip"
if (Test-Path $ZipPath) {
    Remove-Item -Path $ZipPath -Force
}
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -CompressionLevel Optimal

# The same files as an installer. Inno Setup is part of GitHub's Windows runners.
$InnoSetup = Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"
if (Test-Path $InnoSetup) {
    & $InnoSetup /Qp "/DVersion=$Version" "/DStage=$StageDir" "/DOutput=$DistDir" "/DName=$StageName-setup" (Join-Path $PSScriptRoot "thoptera.iss")
    if ($LASTEXITCODE -ne 0) {
        throw "building the installer failed with exit code $LASTEXITCODE"
    }
} else {
    Write-Host "Inno Setup 6 is not installed: no installer"
}

Write-Host "Packaged Windows archive: $ZipPath"
Get-Item $ZipPath | Select-Object Name, Length
