#!/usr/bin/env bash
# Checks the exact disk image that will be uploaded, including an installed copy.
set -euo pipefail
dmg="$1" version="$2"
work="$(mktemp -d)"
mount="$work/mount"
mounted=0
cleanup() {
  if [ "$mounted" = "1" ]; then
    hdiutil detach "$mount" || return 1
  fi
  rm -rf "$work"
}
trap cleanup EXIT

mkdir "$mount"
hdiutil attach -nobrowse -readonly -mountpoint "$mount" "$dmg"
mounted=1
test "$(readlink "$mount/Applications")" = /Applications
app="$work/Applications/Swoopdl.app"
mkdir -p "$(dirname "$app")"
ditto "$mount/Swoopdl.app" "$app"
hdiutil detach "$mount"
mounted=0

appex="$app/Contents/PlugIns/Swoopdl.appex"
for bundle in "$app" "$appex"; do
  test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$bundle/Contents/Info.plist")" = "$version"
done
test "$(/usr/libexec/PlistBuddy -c 'Print :NSExtension:NSExtensionPointIdentifier' "$appex/Contents/Info.plist")" = com.apple.Safari.web-extension
test -s "$appex/Contents/Resources/manifest.json"
for binary in "$app"/Contents/MacOS/{swoopdl,swoopdl-cli,swoopdl-mcp,swoopdl-nmhost} \
              "$appex"/Contents/MacOS/{SwoopdlExtension,swoopdl-nmhost}; do
  test "$(xcrun lipo -archs "$binary")" = arm64
done
codesign --verify --strict --deep "$app"
cli_version="$("$app/Contents/MacOS/swoopdl-cli" --version)"
printf '%s\n' "$cli_version"
[[ "$cli_version" = *" $version" ]]
