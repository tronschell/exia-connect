#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
profile=${1:-release}
export CONNECT_ICONSET="$PWD/target/Exia.iconset"
case "$profile" in
  release) cargo build --locked --release ;;
  debug) cargo build --locked ;;
  *) echo "Expected release or debug." >&2; exit 1 ;;
esac
version=$(awk -F'"' '/^version = /{print $2;exit}' Cargo.toml)
mkdir -p dist
work=$(mktemp -d "$PWD/target/pack.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
app="$work/Exia Connect.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp LICENSE licenses/LGPL-2.1.txt licenses/OFL.txt licenses/NOTICES.md "$app/Contents/Resources/"
iconutil -c icns "$CONNECT_ICONSET" -o "$app/Contents/Resources/Exia.icns"
install -m 755 "target/$profile/exia-connect" "$app/Contents/MacOS/Exia Connect"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>com.projectexia.connect</string>
<key>CFBundleName</key><string>Exia Connect</string>
<key>CFBundleExecutable</key><string>Exia Connect</string>
<key>CFBundleIconFile</key><string>Exia.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSHighResolutionCapable</key><true/>
<key>LSUIElement</key><true/>
<key>NSLocalNetworkUsageDescription</key><string>Find paired iPhones, iPads and Apple TVs for installation.</string>
</dict></plist>
PLIST
if [[ -n "${CONNECT_IDENTITY:-}" ]]; then
    codesign --force --timestamp --options runtime --sign "$CONNECT_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --deep --strict "$app"
setup="$work/Install Exia Connect.app"
mkdir -p "$setup/Contents/MacOS" "$setup/Contents/Resources/Install"
cp "$app/Contents/Resources/Exia.icns" LICENSE licenses/LGPL-2.1.txt licenses/OFL.txt licenses/NOTICES.md "$setup/Contents/Resources/"
install -m 755 "target/$profile/exia-connect" "$setup/Contents/MacOS/Install Exia Connect"
cp "$app/Contents/Info.plist" "$setup/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string com.projectexia.connect.setup "$setup/Contents/Info.plist"
plutil -replace CFBundleName -string "Install Exia Connect" "$setup/Contents/Info.plist"
plutil -replace CFBundleExecutable -string "Install Exia Connect" "$setup/Contents/Info.plist"
plutil -remove LSUIElement "$setup/Contents/Info.plist"
ditto "$app" "$setup/Contents/Resources/Install/Exia Connect.app"
if [[ -n "${CONNECT_IDENTITY:-}" ]]; then
    codesign --force --timestamp --options runtime --sign "$CONNECT_IDENTITY" "$setup"
else
    codesign --force --sign - "$setup"
fi
codesign --verify --deep --strict "$setup"
ditto -c -k --keepParent "$setup" "$work/Exia-Connect-macOS-$(uname -m).zip"
if [[ -e "dist/Exia Connect.app" ]]; then
    mv "dist/Exia Connect.app" "$work/old.app"
fi
mv "$app" dist/
mv "$work/Exia-Connect-macOS-$(uname -m).zip" dist/
