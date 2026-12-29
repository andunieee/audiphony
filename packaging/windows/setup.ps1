# Build dist\podmaster (podmaster.exe and libmpv-2.dll) and its installer. Needs Inno Setup 6 and 7-Zip.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..")
try { $tag = git describe --tags --match 'v[0-9]*' --abbrev=0 2>$null } catch { $tag = $null }
$version = if ($LASTEXITCODE -eq 0 -and $tag) { $tag.Trim().TrimStart('v') } else { "0.0.0" }
cargo build --release --locked --bin podmaster
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path dist\podmaster | Out-Null
Copy-Item target\release\podmaster.exe dist\podmaster\

$mpv = "mpv-dev-x86_64-20261108-git-55d3feb45c.7z"
$hash = "7c147cb7ceaba717414e782ef4398de728f679db6e86daaa8aeb175670cb7994"
$archive = Join-Path $env:TEMP $mpv
curl.exe -fsSL --retry 3 -o $archive "https://downloads.sourceforge.net/project/mpv-player-windows/libmpv/$mpv"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $hash) { throw "$mpv is not the expected file" }
$sevenZip = (Get-Command 7z.exe -ErrorAction SilentlyContinue).Source
if (-not $sevenZip) { $sevenZip = "$env:ProgramFiles\7-Zip\7z.exe" }
& $sevenZip e -y "-odist\podmaster" $archive libmpv-2.dll
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $iscc) { $iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
& $iscc /Q "/DVersion=$version" "/DApp=$(Resolve-Path dist\podmaster)" "/DOutput=$(Resolve-Path dist)" packaging\windows\podmaster.iss
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
