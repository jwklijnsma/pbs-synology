#!/usr/bin/env bash
# Build one Synology package (.spk).
#
#   tools/build-spk.sh <arch> <dsm-major> <pbs-agent-binary> <out-dir> [version] [build]
#
#   arch:       x86_64 | i686 | armv7 | armv8
#   dsm-major:  6 | 7
#
# Produces <out-dir>/PBSAgent-<arch>-<version>-<build>-dsm<major>.spk
set -euo pipefail

ARCH="${1:?arch}"
DSM="${2:?dsm major (6 or 7)}"
BIN="${3:?path to pbs-agent binary}"
OUT="${4:?output dir}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${5:-$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)}"
BUILD="${6:-1}"

# Synology platform names per CPU family. DSM matches the INFO arch list
# against the NAS's platform (e.g. "alpine" for the DS1515 / AL-314,
# "avoton" for the DS1515+ / Atom C2538, "evansport" for the DS214play).
case "$ARCH" in
    x86_64) INFO_ARCH="x86_64 avoton braswell bromolow cedarview apollolake geminilake denverton broadwell broadwellnk broadwellnkv2 broadwellntbap purley r1000 v1000 epyc7002 kvmx64 grantley dockerx64 x64" ;;
    i686)   INFO_ARCH="i686 evansport x86" ;;
    armv7)  INFO_ARCH="armv7 alpine alpine4k armada370 armada375 armada38x armadaxp comcerto2k monaco" ;;
    armv8)  INFO_ARCH="armv8 aarch64 rtd1296 rtd1619b armada37xx" ;;
    *) echo "unknown arch $ARCH" >&2; exit 1 ;;
esac

case "$DSM" in
    6) OS_MIN="6.0-7321"; OS_MAX="7.0-40000" ;;
    7) OS_MIN="7.0-40000"; OS_MAX="" ;;
    *) echo "dsm-major must be 6 or 7" >&2; exit 1 ;;
esac

[ -x "$BIN" ] || { echo "binary $BIN not found or not executable" >&2; exit 1; }
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# DSM loads ui/style.css of every installed package into its own pages, sign-in
# page included, where our generic rules (.tab, button, body) would break DSM.
if [ -e "$ROOT/package/ui/style.css" ]; then
    echo "package/ui/style.css is loaded by DSM itself; use another file name" >&2
    exit 1
fi

# --- package.tgz: what gets unpacked to /var/packages/PBSAgent/target ---
INNER="$WORK/inner"
mkdir -p "$INNER/bin" "$INNER/etc"
install -m 0755 "$BIN" "$INNER/bin/pbs-agent"
cp -a "$ROOT/package/ui" "$INNER/ui"
install -m 0644 "$ROOT/package/etc/env.sh" "$INNER/etc/env.sh"
install -m 0644 "$ROOT/LICENSE" "$INNER/LICENSE"
install -m 0644 "$ROOT/README.md" "$INNER/README.md"
chmod 0755 "$INNER/ui/api.cgi"
EXTRACT_KB=$(( $(du -sk "$INNER" | cut -f1) + 1 ))
tar --owner=0 --group=0 --numeric-owner -C "$INNER" -czf "$WORK/package.tgz" .

# --- outer spk ---
SPK="$WORK/spk"
mkdir -p "$SPK/conf" "$SPK/scripts"
cp "$WORK/package.tgz" "$SPK/package.tgz"
install -m 0644 "$ROOT/package/conf/privilege-dsm$DSM" "$SPK/conf/privilege"
install -m 0644 "$ROOT/package/conf/resource" "$SPK/conf/resource"
install -m 0755 "$ROOT"/package/scripts/* "$SPK/scripts/"
install -m 0644 "$ROOT/package/PACKAGE_ICON.PNG" "$ROOT/package/PACKAGE_ICON_256.PNG" "$SPK/"
install -m 0644 "$ROOT/LICENSE" "$SPK/LICENSE"

{
    echo "package=\"PBSAgent\""
    echo "version=\"$VERSION-$BUILD\""
    echo "arch=\"$INFO_ARCH\""
    echo "displayname=\"PBS Agent\""
    echo "description=\"Back up shared folders to a Proxmox Backup Server: deduplicated, incremental pxar archives with file-level restore, scheduled from DSM.\""
    echo "maintainer=\"Jan Wiebe Klijnsma\""
    echo "maintainer_url=\"https://github.com/jwklijnsma/pbs-synology\""
    echo "distributor=\"jwklijnsma\""
    echo "distributor_url=\"https://github.com/jwklijnsma/pbs-synology\""
    echo "support_url=\"https://github.com/jwklijnsma/pbs-synology/issues\""
    echo "helpurl=\"https://github.com/jwklijnsma/pbs-synology#readme\""
    echo "os_min_ver=\"$OS_MIN\""
    [ -n "$OS_MAX" ] && echo "os_max_ver=\"$OS_MAX\""
    echo "dsmuidir=\"ui\""
    echo "dsmappname=\"SYNO.SDS._ThirdParty.App.PBSAgent\""
    echo "thirdparty=\"yes\""
    echo "startable=\"yes\""
    echo "ctl_stop=\"yes\""
    echo "silent_upgrade=\"yes\""
    echo "beta=\"no\""
    echo "extractsize=\"$EXTRACT_KB\""
    echo "create_time=\"$(date -u +%Y%m%d-%H:%M:%S)\""
    echo "checksum=\"$(md5sum "$WORK/package.tgz" | cut -d' ' -f1)\""
} > "$SPK/INFO"

NAME="PBSAgent-$ARCH-$VERSION-$BUILD-dsm$DSM.spk"
# An .spk is a plain (uncompressed) tar with INFO first.
( cd "$SPK" && tar --owner=0 --group=0 --numeric-owner -cf "$OUT/$NAME" INFO package.tgz conf scripts PACKAGE_ICON.PNG PACKAGE_ICON_256.PNG LICENSE )
echo "$OUT/$NAME"
