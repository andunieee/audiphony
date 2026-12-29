#!/usr/bin/env bash
# Print a PKGBUILD that repackages podmaster.tar.gz, the release tarball, put next to it.
# Usage: packaging/arch/pkgbuild.sh VERSION > PKGBUILD
set -euo pipefail
cat <<PKGBUILD
# Maintainer: andunie <andunie@cassis.cash>
pkgname=podmaster-bin
pkgver=$1
pkgrel=1
pkgdesc="Podcast player for RSS, nostr and YouTube"
arch=('x86_64')
url="https://github.com/andunieee/podmaster"
license=('AGPL-3.0-or-later')
depends=('gcc-libs' 'fontconfig' 'freetype2' 'libglvnd' 'libxkbcommon' 'mpv')
optdepends=('yt-dlp: YouTube podcasts')
provides=('podmaster')
conflicts=('podmaster')
options=('!strip' '!debug')
source=('podmaster.tar.gz')
sha256sums=('SKIP')

package() {
  cp -r "\${srcdir}/podmaster/usr" "\${pkgdir}/"
}
PKGBUILD
