#!/usr/bin/env bash
# Builds the experimental Apple Silicon release in target/dist/:
#   Swoopdl-<version>-macos-arm64-experimental.dmg
# The app is ad-hoc signed by default. macOS may block it at first launch.
# Chromium and Firefox extensions are bundled with local setup instructions, and Safari runs
# the native app extension embedded in Swoopdl.app.
# Needs: macOS with Xcode command line tools, rustup, PowerShell, Node.js, and signing tools.
#   tools/installer/build-macos.sh [--no-build]
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
for required in LICENSE ATTRIBUTION.md; do
  [ -s "$root/$required" ] || { echo "missing required packaging file: $required" >&2; exit 1; }
done
dist="$root/target/dist"
version="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$root/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
programs=(swoopdl swoopdl-nmhost swoopdl-cli swoopdl-mcp)
target=aarch64-apple-darwin

if [ "${1:-}" != "--no-build" ]; then
  rustup target add "$target"
  # The build machine's paths out of the programs (#25), as build-linux.sh does.
  CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"$'\x1f'"--remap-path-prefix=$root=sdl" \
    cargo build --locked --release --target "$target" -p sdl-app -p sdl-nmhost -p sdl-cli -p sdl-mcp
fi
pwsh -NoLogo -NoProfile -File "$root/tools/extension/pack.ps1"
pwsh -NoLogo -NoProfile -File "$root/tools/extension/stage-release.ps1" -Target "$target"
node "$root/tools/extension/check-pack.mjs" "$root/target/$target/release"
sign="${SDL_MACOS_IDENTITY:--}"
# A real identity also gets the hardened runtime (notarization needs it).
sign_opts=()
[ "$sign" = "-" ] || sign_opts=(--options runtime --timestamp)

mkdir -p "$dist"
stage="$dist/stage-macos"
rm -rf "$stage"
mkdir -p "$stage"

# The icon: every size macOS asks for, from the approved Swoopdl mark.
set_dir="$stage/AppIcon.iconset"
mkdir -p "$set_dir"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" "$root/art/Swoopdl.png" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  sips -z "$d" "$d" "$root/art/Swoopdl.png" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set_dir" -o "$stage/AppIcon.icns"

bin="$root/target/$target/release"
name="Swoopdl-$version-macos-arm64-experimental"
app="$stage/dmg/Swoopdl.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# Gather the programs' debug symbols before stripping. The matching UUID stays in the binaries.
syms=()
for p in "${programs[@]}"; do
  dsymutil "$bin/$p" -o "$stage/dsym/$p.dSYM"
  syms+=("$stage/dsym/$p.dSYM")
done
python3 "$root/tools/installer/symbols.py" macos-arm64 "$version" "$dist" "${syms[@]}"
for p in "${programs[@]}"; do
  cp "$bin/$p" "$app/Contents/MacOS/$p"
  strip -S -x "$app/Contents/MacOS/$p"
done
cp "$root/LICENSE" "$root/ATTRIBUTION.md" "$app/Contents/Resources/"
cp "$stage/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
cp -R "$bin/extension" "$app/Contents/Resources/extension"
chmod +x "$app/Contents/Resources/extension/install-local.sh" \
  "$app/Contents/Resources/extension/Set up browser extension.command"

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Swoopdl</string>
  <key>CFBundleDisplayName</key><string>Swoopdl</string>
  <key>CFBundleIdentifier</key><string>app.swoopdl.desktop</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>swoopdl</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
bash "$root/tools/safari/build-appex.sh" "$app" arm64-apple-macos14.0 \
  "$bin/extension/safari" "$app/Contents/MacOS/swoopdl-nmhost" "$version" "$sign"

# Sign helpers first, then sign the app without --deep to preserve the Safari extension entitlements.
for p in "${programs[@]}"; do
  [ "$p" = swoopdl ] || codesign --force ${sign_opts[@]+"${sign_opts[@]}"} --sign "$sign" "$app/Contents/MacOS/$p"
done
codesign --force ${sign_opts[@]+"${sign_opts[@]}"} --sign "$sign" "$app"
codesign --verify --strict --deep "$app"
if [ -n "${SDL_NOTARY_PROFILE:-}" ]; then
  # Apple scans a zip of the app; the ticket is stapled to the app, so it also opens offline.
  ditto -c -k --keepParent "$app" "$stage/notarize.zip"
  xcrun notarytool submit "$stage/notarize.zip" --keychain-profile "$SDL_NOTARY_PROFILE" --wait
  xcrun stapler staple "$app"
  rm -f "$stage/notarize.zip"
fi

# The disk image: the app next to a link to Applications, to drag it there. LZMA (ULMO, macOS
# 10.15 and later; the app needs 11) packs it tighter than zlib (UDZO).
ln -s /Applications "$stage/dmg/Applications"
cp "$root/tools/extension/Set up browser extension.command" "$stage/dmg/"
chmod +x "$stage/dmg/Set up browser extension.command"
rm -f "$dist/$name.dmg"
hdiutil create -volname "Swoopdl" -srcfolder "$stage/dmg" -ov -format ULMO \
  "$dist/$name.dmg"
if [ -n "${SDL_NOTARY_PROFILE:-}" ]; then
  codesign --force --sign "$sign" --timestamp "$dist/$name.dmg"
  xcrun notarytool submit "$dist/$name.dmg" --keychain-profile "$SDL_NOTARY_PROFILE" --wait
  xcrun stapler staple "$dist/$name.dmg"
fi
bash "$root/tools/installer/check-macos.sh" "$dist/$name.dmg" "$version"
rm -rf "$stage"
(cd "$dist" && shasum -a 256 "$name.dmg" > SHA256SUMS-macos.txt)
ls -l "$dist"
