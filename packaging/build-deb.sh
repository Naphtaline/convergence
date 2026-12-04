#!/usr/bin/env bash
# Build a Debian package (.deb) of Convergence.
#
#   packaging/build-deb.sh            → target/debian/convergence_<version>-1_<arch>.deb
#   packaging/build-deb.sh --small    smaller binary for low-power boxes
#
# Needs: cargo, dpkg-deb, dpkg-shlibdeps (package dpkg-dev). No root needed.
# Maintainer field: $DEBFULLNAME <$DEBEMAIL> (default: the project's maintainer).
# Install the result with:  sudo apt install ./target/debian/convergence_*.deb

# Started with `sh build-deb.sh`: run again with bash.
if [ -z "${BASH_VERSION:-}" ]; then exec bash "$0" "$@"; fi
set -euo pipefail

# Started with sudo: build as the user instead (root isn't needed, and
# root-owned files in target/ would break their next cargo build).
if [ "$(id -u)" = 0 ] && [ -n "${SUDO_USER:-}" ] && [ "$SUDO_USER" != root ]; then
    echo "No need for sudo: building as $SUDO_USER." >&2
    exec sudo -u "$SUDO_USER" -H -- bash "$0" "$@"
fi

PROFILE=release
REVISION=${REVISION:-1}
while [ $# -gt 0 ]; do
    case "$1" in
        --small) PROFILE=small ;;
        --revision) REVISION=${2:?--revision needs a number}; shift ;;
        -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

SRC=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31mxx\033[0m %s\n' "$*" >&2; exit 1; }

# rustup installs cargo in ~/.cargo/bin, which may not be on PATH here.
command -v cargo >/dev/null || PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
command -v cargo >/dev/null || die "cargo is missing: install Rust from https://rustup.rs."
for tool in dpkg-deb dpkg-shlibdeps; do
    command -v "$tool" >/dev/null || die "$tool is missing: sudo apt install dpkg-dev"
done

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$SRC/Cargo.toml")
[ -n "$VERSION" ] || die "Can't read the version from Cargo.toml."
ARCH=$(dpkg --print-architecture)
DESCRIPTION=$(sed -n 's/^description *= *"\(.*\)"/\1/p' "$SRC/crates/convergence/Cargo.toml")

NAME=${DEBFULLNAME:-Naphtaline}
EMAIL=${DEBEMAIL:-contact_me_threw_github@not_a_domain.com}

say "Building convergence $VERSION ($PROFILE)"
( cd "$SRC" && cargo build --locked --profile "$PROFILE" -p convergence )

OUT=$SRC/target/debian
WORK=$OUT/work
PKG=$WORK/convergence
rm -rf "$WORK"
mkdir -p "$PKG/DEBIAN"
chmod 755 "$PKG" "$PKG/DEBIAN"

# ------------------------------------------------------------------ files
install -Dm755 "$SRC/target/$PROFILE/convergence" "$PKG/usr/bin/convergence"
strip --strip-unneeded "$PKG/usr/bin/convergence"

sed -e '/^# Install:/,/^#  /d' -e 's|^\(\s*\)convergence$|\1/usr/bin/convergence|' "$SRC/packaging/convergence-session" \
    | install -Dm755 /dev/stdin "$PKG/usr/bin/convergence-session"
sed 's|^Exec=.*|Exec=/usr/bin/convergence-session|' "$SRC/packaging/convergence.desktop" \
    | install -Dm644 /dev/stdin "$PKG/usr/share/xsessions/convergence.desktop"

# Updates from Settings: the root helper, and the polkit rule for it.
install -Dm755 "$SRC/packaging/install-update" "$PKG/usr/lib/convergence/install-update"
install -Dm644 "$SRC/packaging/io.github.naphtaline.convergence.policy" \
    "$PKG/usr/share/polkit-1/actions/io.github.naphtaline.convergence.policy"

install -Dm644 "$SRC/packaging/99-convergence-uinput.rules" \
    "$PKG/usr/lib/udev/rules.d/99-convergence-uinput.rules"
printf 'uinput\n' | install -Dm644 /dev/stdin "$PKG/usr/lib/modules-load.d/convergence.conf"

DOC=$PKG/usr/share/doc/convergence
install -Dm644 "$SRC/packaging/deb/copyright" "$DOC/copyright"
install -Dm644 "$SRC/README.md" "$DOC/README.md"
{
    printf 'convergence (%s-%s) unstable; urgency=medium\n\n' "$VERSION" "$REVISION"
    printf '  * Release %s.\n\n' "$VERSION"
    printf ' -- %s <%s>  %s\n' "$NAME" "$EMAIL" "$(date -R)"
} | gzip -9n > "$DOC/changelog.Debian.gz"
chmod 644 "$DOC/changelog.Debian.gz"

install -m755 "$SRC/packaging/deb/postinst" "$SRC/packaging/deb/postrm" "$PKG/DEBIAN/"

# ------------------------------------------------------------------ control
# Libraries linked at build time (libc, libudev…), found by dpkg-shlibdeps…
SHLIB=$WORK/shlibdeps
mkdir -p "$SHLIB/debian"
printf 'Source: convergence\n\nPackage: convergence\nArchitecture: any\n' > "$SHLIB/debian/control"
LINKED=$(cd "$SHLIB" && dpkg-shlibdeps -O "$PKG/usr/bin/convergence" 2>/dev/null \
    | sed -n 's/^shlibs:Depends=//p')
# …plus the display libraries winit/glutin open at run time (dlopen).
DLOPENED="libx11-6, libxcursor1, libxi6, libxrender1, libxkbcommon0, libxkbcommon-x11-0,
 libgl1, libegl1, libwayland-client0, libwayland-egl1"
# …and the tools it runs: xrandr (resolution), xset (no screen blanking),
# curl (updates, extensions), pkexec (installs and updates).
TOOLS="x11-xserver-utils, curl, pkexec | policykit-1"

HOMEPAGE=$(sed -n 's/^repository *= *"\(.*\)"/\1/p' "$SRC/Cargo.toml")
case "$HOMEPAGE" in ""|*.invalid*) HOMEPAGE= ;; *) HOMEPAGE="Homepage: $HOMEPAGE
" ;; esac

cat > "$PKG/DEBIAN/control" <<EOF
Package: convergence
Version: $VERSION-$REVISION
Architecture: $ARCH
Maintainer: $NAME <$EMAIL>
Installed-Size: $(du -sk --exclude=DEBIAN "$PKG" | cut -f1)
Depends: ${LINKED:+$LINKED, }$DLOPENED, $TOOLS
Recommends: chromium | chromium-browser | google-chrome-stable | brave-browser | microsoft-edge-stable, unzip
Suggests: openbox
Section: x11
Priority: optional
${HOMEPAGE}Description: Smart-TV shell for Linux
 ${DESCRIPTION}
 .
 Pick apps with a game controller from a TV home screen; web apps open full
 screen in Chromium with their own profile. Adds a "Convergence TV" login
 session and a udev rule so the controller can drive apps (uinput).
EOF

# ------------------------------------------------------------------ build
DEB=$OUT/convergence_${VERSION}-${REVISION}_${ARCH}.deb
dpkg-deb --root-owner-group -Zxz --build "$PKG" "$DEB" >/dev/null
rm -rf "$WORK"

say "Built $DEB ($(du -h "$DEB" | cut -f1))"
echo "   Install: sudo apt install $DEB"
echo "   Remove:  sudo apt remove convergence"
