#!/usr/bin/env bash
# Build dist/podmaster-<version>-1.x86_64.rpm from dist/stage (run stage.sh first). Needs rpmbuild.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(packaging/version.sh)
top=$(mktemp -d)
stage=$(realpath dist/stage)
cat > "$top/podmaster.spec" <<SPEC
Name: podmaster
Version: $version
Release: 1
Summary: Podcast player for RSS, nostr and YouTube
License: LicenseRef-Unspecified
URL: https://github.com/andunieee/podmaster
Requires: libxkbcommon.so.0()(64bit)
Requires: libmpv.so.2()(64bit)
Recommends: yt-dlp
%define _build_id_links none
%define __strip /bin/true
%description
Podcast player for RSS, nostr and YouTube.
%install
cp -a $stage/. %{buildroot}/
%files
/usr/bin/podmaster
/usr/share/applications/dev.podmaster.app.desktop
/usr/share/icons/hicolor/*/apps/dev.podmaster.app.png
SPEC
rpmbuild --define "_topdir $top" -bb "$top/podmaster.spec"
cp "$top"/RPMS/x86_64/*.rpm dist/
