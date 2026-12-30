#!/bin/sh
# Build and smoke-test the Debian package on Linux amd64 after cargo build --release.
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Linux ] && [ "$(dpkg --print-architecture)" = amd64 ] || {
    echo 'Build the package on Linux amd64.' >&2
    exit 1
}
bin=target/release/moxsmith
[ -x "$bin" ]
version=$("$bin" --version | sed -n 's/^moxsmith //p')
case "$version" in
    ''|*[!0-9.]*) echo 'Invalid package version.' >&2; exit 1 ;;
esac
cargo_version=$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"]=="moxsmith"))')
[ "$version" = "$cargo_version" ] || { echo 'Binary and manifest versions differ.' >&2; exit 1; }
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root="$stage/root"
doc="$root/usr/share/doc/moxsmith"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$doc" dist
chmod 0755 "$root" "$root/DEBIAN"
install -m 0755 "$bin" "$root/usr/bin/moxsmith"
install -m 0644 LICENSE "$doc/copyright"
# Ship the license notices of the resolved registry dependencies.
cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu > "$stage/metadata.json"
python3 packaging/dependency-notices.py "$stage/metadata.json" "$doc/third-party"
cat > "$root/DEBIAN/control" <<CONTROL
Package: moxsmith
Version: $version
Section: admin
Priority: optional
Architecture: amd64
Maintainer: Moxsmith contributors <maintainers@example.invalid>
Depends: libc6 (>= 2.39), libgcc-s1, perl, curl, ca-certificates, openssh-client, coreutils, systemd, apt, pve-manager (>= 9), pve-manager (<< 10)
Installed-Size: $(du -sk "$root" | cut -f 1)
Description: Terminal maintenance manager for Proxmox VE 9
 Review and update Proxmox nodes, LXC guests and Docker Compose services.
 Agentless and interactive, with dry-run mode and persistent local logs.
 Experimental release.
CONTROL
asset="$PWD/dist/moxsmith_amd64.deb"
dpkg-deb --root-owner-group --build "$root" "$asset"
dpkg-deb --info "$asset"
dpkg-deb --contents "$asset"
[ "$(dpkg-deb -f "$asset" Package)" = moxsmith ]
[ "$(dpkg-deb -f "$asset" Architecture)" = amd64 ]
[ "$(dpkg-deb -f "$asset" Version)" = "$version" ]
dpkg-deb -x "$asset" "$stage/check"
cmp "$bin" "$stage/check/usr/bin/moxsmith"
"$stage/check/usr/bin/moxsmith" --demo --dry-run
(cd dist && sha256sum moxsmith_amd64.deb > SHA256SUMS && sha256sum -c SHA256SUMS)
