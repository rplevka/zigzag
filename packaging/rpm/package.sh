#!/usr/bin/env bash
# Package already-built Linux binaries as a Fedora RPM.
# Usage: bash packaging/rpm/package.sh <source checkout> <version> <binary directory>
set -euo pipefail
[[ $# == 3 && "$2" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || {
    echo "Usage: $0 <source checkout> <version x.y.z> <binary directory>" >&2
    exit 1
}
[[ $(uname -s) == Linux && $(uname -m) == x86_64 ]] || {
    echo 'Package on x86-64 Linux (in a Fedora container).' >&2
    exit 1
}
source_dir=$(cd "$1" && pwd)
version=$2
bin_dir=$(cd "$3" && pwd)
script_dir=$(cd "$(dirname "$0")" && pwd)
packaging_dir=$(cd "$script_dir/.." && pwd)
name="ZigZag-$version-x86_64-fedora"
dist="$source_dir/dist"
mkdir -p "$dist"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
stage="$work/stage"

for binary in zigzag-studio zigzag zigzag-mcp; do
    test -f "$bin_dir/$binary" || {
        echo "Missing binary $bin_dir/$binary" >&2
        exit 1
    }
    install -Dm755 "$bin_dir/$binary" "$stage/usr/bin/$binary"
done

install -d "$stage/usr/share/zigzag/fonts"
cp "$source_dir/fonts/fonts.json" "$source_dir"/fonts/*.ttf "$stage/usr/share/zigzag/fonts/"

app_id=io.github.simpsoka.zigzag
date_iso=$(LC_ALL=C date -u +%F)
date_rpm=$(LC_ALL=C date -u '+%a %b %e %Y' | tr -s ' ')
install -Dm644 "$packaging_dir/linux/$app_id.desktop" "$stage/usr/share/applications/$app_id.desktop"
install -d "$stage/usr/share/metainfo"
sed -e "s/@VERSION@/$version/" -e "s/@DATE@/$date_iso/" \
    "$packaging_dir/linux/$app_id.metainfo.xml" > "$stage/usr/share/metainfo/$app_id.metainfo.xml"
install -Dm644 "$source_dir/src/studio/AppIcon-256.png" "$stage/usr/share/icons/hicolor/256x256/apps/$app_id.png"
install -Dm644 "$packaging_dir/linux/AppIcon-512.png" "$stage/usr/share/icons/hicolor/512x512/apps/$app_id.png"

install -d "$stage/usr/share/licenses/zigzag"
cp "$source_dir/LICENSE" "$source_dir/NOTICE" "$source_dir/THIRD-PARTY-NOTICES.md" "$stage/usr/share/licenses/zigzag/"
install -Dm644 "$packaging_dir/linux/README.txt" "$stage/usr/share/doc/zigzag/README.txt"

topdir="$work/rpmbuild"
mkdir -p "$topdir/BUILD" "$topdir/RPMS" "$topdir/SOURCES" "$topdir/SPECS" "$topdir/SRPMS"
spec="$topdir/SPECS/zigzag.spec"
sed -e "s/@VERSION@/$version/g" -e "s/@DATE@/$date_rpm/g" "$script_dir/zigzag.spec.in" > "$spec"
if ! rpmbuild -bb --define "_topdir $topdir" --define "zigzag_stage $stage" "$spec" > "$work/rpmbuild.log" 2>&1; then
    tail -n 80 "$work/rpmbuild.log" >&2
    exit 1
fi
built=$(find "$topdir/RPMS" -type f -name '*.rpm' | head -n 1)
test -n "$built" || {
    echo 'rpmbuild produced no RPM.' >&2
    exit 1
}
out="$dist/$name.rpm"
cp "$built" "$out"
(
    cd "$dist"
    sha256sum "$name.rpm" > SHA256SUMS-rpm.txt
    sha256sum -c SHA256SUMS-rpm.txt
)

qip=$(rpm -qip "$out")
grep -Eq '^Name[[:space:]]*: zigzag$' <<<"$qip"
grep -Eq "^Version[[:space:]]*: ${version//./\\.}\$" <<<"$qip"
grep -Eq '^Architecture[[:space:]]*: x86_64$' <<<"$qip"
files=$(rpm -qlp "$out")
for path in \
    /usr/bin/zigzag-studio /usr/bin/zigzag /usr/bin/zigzag-mcp \
    /usr/share/zigzag/fonts/fonts.json \
    /usr/share/applications/io.github.simpsoka.zigzag.desktop \
    /usr/share/metainfo/io.github.simpsoka.zigzag.metainfo.xml \
    /usr/share/icons/hicolor/256x256/apps/io.github.simpsoka.zigzag.png \
    /usr/share/icons/hicolor/512x512/apps/io.github.simpsoka.zigzag.png \
    /usr/share/licenses/zigzag/LICENSE \
    /usr/share/licenses/zigzag/NOTICE \
    /usr/share/licenses/zigzag/THIRD-PARTY-NOTICES.md \
    /usr/share/doc/zigzag/README.txt; do
    grep -Fxq "$path" <<<"$files" || {
        echo "RPM is missing $path" >&2
        exit 1
    }
done
echo "Built $out"
