#!/usr/bin/env bash
set -euo pipefail
umask 022

usage() {
  echo 'usage: pack-macos.sh <absolute-empty-work-directory> [--sign] [--pack-id <id>] [--version <x.y.z>] [--binary <path>] [--cargo-target-dir <absolute-path>]' >&2
  exit 2
}
[[ $# -ge 1 ]] || usage
work="$1"; shift
sign=0; pack_id=ScripturaApp; version=''; binary=''; cargo_target_dir=''
while [[ $# -gt 0 ]]; do
  case "$1" in
    --sign) sign=1 ;;
    --pack-id) [[ $# -ge 2 ]] || usage; pack_id="$2"; shift ;;
    --version) [[ $# -ge 2 ]] || usage; version="$2"; shift ;;
    --binary) [[ $# -ge 2 ]] || usage; binary="$2"; shift ;;
    --cargo-target-dir) [[ $# -ge 2 ]] || usage; cargo_target_dir="$2"; shift ;;
    *) usage ;;
  esac
  shift
done

[[ "$work" = /* ]] || { echo 'Specify an absolute path.' >&2; exit 1; }
[[ -d "$work" && ! -L "$work" && -z "$(ls -A "$work")" ]] || { echo 'The work directory must be an empty, ordinary directory.' >&2; exit 1; }
[[ "$(uname -s)-$(uname -m)" = "Darwin-arm64" ]] || { echo 'Pack on Apple Silicon macOS.' >&2; exit 1; }
[[ "$pack_id" =~ ^[A-Za-z][A-Za-z0-9]*$ ]] || { echo 'The packId must be alphanumeric.' >&2; exit 1; }
[[ -z "$version" || "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'The version must be x.y.z.' >&2; exit 1; }
if [[ "$sign" = 1 && -n "$binary" ]]; then
  echo '--sign cannot be combined with --binary (a prebuilt binary may contain test-only features).' >&2
  exit 1
fi
if [[ -n "$binary" ]]; then
  [[ "$binary" = /* && -f "$binary" ]] || { echo 'The binary must be an absolute path to an existing file.' >&2; exit 1; }
fi
if [[ -n "$cargo_target_dir" ]]; then
  [[ -z "$binary" ]] || { echo '--cargo-target-dir cannot be combined with --binary.' >&2; exit 1; }
  [[ "$cargo_target_dir" = /* ]] || { echo 'The cargo target directory must be an absolute path.' >&2; exit 1; }
fi
vpk_expected="$(sed -n 's/^velopack *=.*version *= *"=\{0,1\}\([^"]*\)".*/\1/p' "$(dirname "$0")/../../Cargo.toml" | head -n 1)"
[[ -n "$vpk_expected" ]] || { echo 'Could not read the velopack crate version from Cargo.toml.' >&2; exit 1; }
vpk_help="$(vpk --skip-updates --help 2>&1 | sed $'s/\x1b\\[[0-9;]*m//g')"
grep -qF "Velopack CLI $vpk_expected" <<<"$vpk_help" || { echo "Velopack CLI $vpk_expected (the velopack crate version in Cargo.toml) is required. Install the latest stable vpk and update the velopack crate to it (re-check src/app_update/trust.rs against the new nupkg layout)." >&2; exit 1; }
command -v python3 >/dev/null || { echo 'python3 is required.' >&2; exit 1; }

team_id='SL228Y8UUR'
requirement="anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$team_id\""
signing=()
if [[ "$sign" = 1 ]]; then
  for name in SCRIPTURA_MAC_SIGN_APP_IDENTITY SCRIPTURA_MAC_SIGN_INSTALL_IDENTITY SCRIPTURA_MAC_NOTARY_PROFILE SCRIPTURA_MAC_KEYCHAIN; do
    [[ -n "${!name:-}" ]] || { echo "Set $name to sign and notarize." >&2; exit 1; }
  done
  [[ "$SCRIPTURA_MAC_KEYCHAIN" = /* && -f "$SCRIPTURA_MAC_KEYCHAIN" ]] || { echo 'SCRIPTURA_MAC_KEYCHAIN must be an absolute path to a keychain file.' >&2; exit 1; }
  [[ "$SCRIPTURA_MAC_SIGN_APP_IDENTITY" == *"($team_id)" ]] || { echo 'The application identity is not for the expected team.' >&2; exit 1; }
  [[ "$SCRIPTURA_MAC_SIGN_INSTALL_IDENTITY" == *"($team_id)" ]] || { echo 'The installer identity is not for the expected team.' >&2; exit 1; }
  signing=(
    --signAppIdentity "$SCRIPTURA_MAC_SIGN_APP_IDENTITY"
    --signInstallIdentity "$SCRIPTURA_MAC_SIGN_INSTALL_IDENTITY"
    --notaryProfile "$SCRIPTURA_MAC_NOTARY_PROFILE"
    --keychain "$SCRIPTURA_MAC_KEYCHAIN"
  )
  original_keychains=()
  while IFS= read -r item; do
    item="$(printf '%s' "$item" | sed 's/^[[:space:]]*"//;s/"[[:space:]]*$//')"
    [[ -n "$item" ]] && original_keychains+=("$item")
  done < <(security list-keychains -d user)
  restore_keychains() { security list-keychains -d user -s ${original_keychains[@]+"${original_keychains[@]}"}; }
  trap restore_keychains EXIT
  security list-keychains -d user -s "$SCRIPTURA_MAC_KEYCHAIN" ${original_keychains[@]+"${original_keychains[@]}"}
fi

repo="$(cd "$(dirname "$0")/../.." && pwd -P)"
case "$work/" in
  "$repo/"*) echo 'The work directory must be outside the repository.' >&2; exit 1 ;;
esac
mkdir "$work/payload" "$work/packages" "$work/tmp" "$work/verify"
export TMPDIR="$work/tmp"
cd "$repo"
if [[ -z "$version" ]]; then
  version="$(cargo metadata --locked --no-deps --format-version 1 | python3 -c 'import json,sys; print([p for p in json.load(sys.stdin)["packages"] if p["name"]=="scriptura"][0]["version"])')"
fi
if [[ -n "$binary" ]]; then
  cp "$binary" "$work/payload/scriptura"
else
  cargo_target="${cargo_target_dir:-$work/target}"
  cargo build --locked --release --target aarch64-apple-darwin --target-dir "$cargo_target" --bin scriptura
  cp "$cargo_target/aarch64-apple-darwin/release/scriptura" "$work/payload/scriptura"
fi
chmod 755 "$work/payload/scriptura"
[[ "$(lipo -archs "$work/payload/scriptura")" = arm64 ]] || { echo 'The executable is not Apple Silicon only.' >&2; exit 1; }

bundle_id="com.kagayoi.$(tr '[:upper:]' '[:lower:]' <<<"$pack_id")"
vpk --skip-updates pack \
  --packId "$pack_id" --packTitle Scriptura --packAuthors Kagayoi \
  --packVersion "$version" --channel osx --runtime osx-arm64 \
  --mainExe scriptura --packDir "$work/payload" --outputDir "$work/packages" \
  --bundleId "$bundle_id" --delta None \
  --icon "$repo/assets/icons/scriptura.icns" \
  --signEntitlements "$repo/scripts/velopack/macos.entitlements" \
  ${signing[@]+"${signing[@]}"}

packages="$work/packages"
nupkg="$packages/$pack_id-$version-osx-full.nupkg"
setup="$packages/$pack_id-osx-Setup.pkg"
for required in "releases.osx.json" "$(basename "$nupkg")" "$(basename "$setup")" "$pack_id-osx-Portable.zip"; do
  [[ -f "$packages/$required" ]] || { echo "Expected output was not generated: $required" >&2; exit 1; }
done
cp "$setup" "$packages/$pack_id-$version-osx-Setup.pkg"

app="$work/verify/Scriptura.app"
python3 - "$nupkg" "$app" "$pack_id" <<'PY'
import os, re, sys, zipfile
import xml.etree.ElementTree as ElementTree
nupkg, app, pack_id = sys.argv[1:]
prefix = re.compile(r"lib[\\/][^\\/]*[\\/]")
main = updater = 0
links = []
seen = set()
with zipfile.ZipFile(nupkg) as archive:
    # manifest（最初の *.nuspec）の id と mainExe。
    nuspec = next((info for info in archive.infolist() if info.filename.endswith(".nuspec")), None)
    if nuspec is None:
        sys.exit("The package has no manifest.")
    values = {}
    for element in ElementTree.fromstring(archive.read(nuspec)).iter():
        field = element.tag.rsplit("}", 1)[-1]
        if field in ("id", "mainExe"):
            if field in values:
                sys.exit(f"The manifest repeats {field}.")
            values[field] = element.text or ""
    if values != {"id": pack_id, "mainExe": "scriptura"}:
        sys.exit("The manifest has a value that the app does not allow.")
    for info in archive.infolist():
        name = info.filename
        if not name.isascii() or "\\" in name or ":" in name or any(not part or part.endswith((".", " ")) for part in name.removesuffix("/").split("/")):
            sys.exit(f"Entry name not allowed: {name}")
        # 重複は、展開する項目は lib/<任意>/ を除いた書き出し先（リンクは作るリンクのパス）で比べる。
        extracted = bool(prefix.search(name)) and not name.endswith("/")
        # 展開は名前の途中の lib/<任意>/ も除くので、展開対象は lib/app/ 配下で、除去が先頭だけのものにする。
        if extracted and (not name.startswith("lib/app/") or prefix.search(name[len("lib/app/"):])):
            sys.exit(f"Entry name not allowed: {name}")
        written = re.sub(r".__symlink$", "", prefix.sub("", name, count=1)) if extracted else name
        key = (extracted, written.casefold())
        if key in seen:
            sys.exit(f"Duplicate entry name: {name}")
        seen.add(key)
        main += name.lower() == "lib/app/contents/macos/scriptura"
        updater += name.lower() == "lib/app/contents/macos/updatemac"
        if not extracted:
            continue
        relative = prefix.sub("", name, count=1)
        target = os.path.join(app, relative)
        # crate の判定（.__symlink$ の先頭の . は任意の1文字）に合わせる。
        if re.search(r".__symlink$", relative):
            links.append((re.sub(r".__symlink$", "", relative), archive.read(info).decode().rstrip("/")))
            continue
        os.makedirs(os.path.dirname(target), exist_ok=True)
        with open(target, "wb") as out:
            out.write(archive.read(info))
        os.chmod(target, 0o755)
# アプリ側（trust.rs の check_mac_links）と同じく、バンドルの外へ出るリンクと、別のリンクを親にする
# リンクを拒否する。
link_paths = {link.rstrip("/").lower() for link, _ in links}
for link, destination in links:
    parts = link.rstrip("/").lower().split("/")
    if any("/".join(parts[:end]) in link_paths for end in range(1, len(parts))):
        sys.exit(f"Link under another link: {link}")
    if not link.isascii() or not destination.isascii() or not destination or destination.startswith("/") or "\0" in destination:
        sys.exit(f"Link not allowed: {link}")
    resolved = parts[:-1]
    for part in destination.lower().split("/"):
        if part == "..":
            # 途中のどこかがリンクなら、".." はリンク先から戻るので見かけより外へ出られる。
            if not resolved or any("/".join(resolved[:end]) in link_paths for end in range(1, len(resolved) + 1)):
                sys.exit(f"Link points outside the application: {link}")
            resolved.pop()
        elif part not in ("", "."):
            resolved.append(part)
for link, destination in links:
    link = os.path.join(app, link)
    os.makedirs(os.path.dirname(link), exist_ok=True)
    os.symlink(destination, link)
if main != 1 or updater != 1:
    sys.exit("The package must contain exactly one main executable and one UpdateMac.")
PY
if [[ "$sign" = 1 ]]; then
  codesign --verify --deep --strict "-R=$requirement" "$app" || { echo 'The packaged app does not satisfy the Developer ID requirement.' >&2; exit 1; }
  assessment="$(spctl --assess --type execute -vv "$app" 2>&1)" || { echo 'The packaged app is not accepted by Gatekeeper.' >&2; exit 1; }
  grep -q 'source=Notarized Developer ID' <<<"$assessment" || { echo 'The packaged app is not notarized.' >&2; exit 1; }
  pkgutil --check-signature "$setup" >/dev/null
  xcrun stapler validate "$setup" >/dev/null
  spctl --assess --type install "$setup"
  echo 'Verified the Developer ID signature of the packaged app and the notarized installer.'
else
  echo 'Unsigned package (validation only). Do not publish it.'
fi
ls -la "$packages"
shasum -a 256 "$packages"/*.pkg "$packages"/*.nupkg
