<#
.SYNOPSIS
Build Linux (Debian 12/13, amd64) binaries of nestris-highscore via Docker.

.DESCRIPTION
Builds inside a Debian bookworm Rust container, so the binaries link against
bookworm's glibc and run on Debian 12 and 13. Same pattern as
nestris-core/tools/build-station-deb.ps1: source mounted read-only, cargo
target/home/rustup in Docker volumes (nestris-hs-*) for incremental rebuilds.
`docker volume rm nestris-hs-target nestris-hs-cargo nestris-hs-rustup`
resets them. Results land in dist/linux/.

Until phase 9 (Debian package) this builds plain binaries:
  - hs-probe    phase-0 hardware test (Slint on KMS + touch)
  - nestris-hs  the app

Runtime libraries needed on the station (Debian packages):
  libinput10 libudev1 libxkbcommon0 libgbm1 libdrm2 libegl1 libgles2 fontconfig

.PARAMETER Package
Which package to build: hs-probe (default), nestris-hs or all.

.EXAMPLE
./tools/build-linux.ps1
./tools/build-linux.ps1 -Package all
#>
param(
    [ValidateSet("hs-probe", "nestris-hs", "all")]
    [string]$Package = "hs-probe"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root "dist/linux"
# nestris-ngf is a path dependency on the sibling repo ../nestris-core.
$core = Join-Path (Split-Path -Parent $root) "nestris-core"
if (-not (Test-Path (Join-Path $core "crates/nestris-ngf"))) { throw "../nestris-core not found next to this repo" }
New-Item -ItemType Directory -Force $dist | Out-Null

docker version --format '{{.Server.Version}}' *> $null
if ($LASTEXITCODE -ne 0) {
    throw "Docker is not running. Start Docker Desktop (Linux containers) and retry."
}

$pkgs = if ($Package -eq "all") { "hs-probe nestris-hs" } else { $Package }
$script = @"
set -e
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends \
  libinput-dev libudev-dev libxkbcommon-dev libgbm-dev libdrm-dev \
  libegl-dev libgles-dev libfontconfig-dev libwayland-dev >/dev/null
for p in $pkgs; do
  cargo build --release --locked -p `$p
  cp /target/release/`$p /out/
done
ls -la /out
"@ -replace "`r", ""

Write-Host "Building $pkgs (Debian bookworm, amd64) -> dist/linux/" -ForegroundColor Cyan
docker run --rm `
    -v "${root}:/src:ro" `
    -v "${core}:/nestris-core:ro" `
    -v "${dist}:/out" `
    -v nestris-hs-target:/target `
    -v nestris-hs-cargo:/usr/local/cargo `
    -v nestris-hs-rustup:/usr/local/rustup `
    -e CARGO_TARGET_DIR=/target `
    -w /src `
    rust:1-bookworm `
    sh -c $script
if ($LASTEXITCODE -ne 0) { throw "docker build failed ($LASTEXITCODE)" }
Write-Host "OK: $dist" -ForegroundColor Green
