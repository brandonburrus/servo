#!/bin/zsh
# Put Chromium and its helpers into an app that Tauri has built, and sign it for this Mac only.
# chromium.sh <app> <folder with "Chromium Embedded Framework.framework"> <helper program>
set -eu
app=$1 from=$2 program=$3
into="$app/Contents/Frameworks"
mkdir -p "$into"
/bin/cp -Rf "$from/Chromium Embedded Framework.framework" "$into/"
codesign --force --sign - "$into/Chromium Embedded Framework.framework"
# Chromium starts each by its name.
for kind in "" " (Alerts)" " (GPU)" " (Plugin)" " (Renderer)"; do
  name="Servo Tauri Helper$kind"
  helper="$into/$name.app/Contents"
  mkdir -p "$helper/MacOS"
  /bin/cp -f "$program" "$helper/MacOS/$name"
  id="dev.getservo.tauri.helper$(print -r -- "$kind" | tr -d ' ()' | tr A-Z a-z)"
  plutil -create xml1 "$helper/Info.plist"
  for pair in "CFBundleExecutable=$name" "CFBundleName=$name" "CFBundleIdentifier=$id" CFBundlePackageType=APPL CFBundleVersion=0.0.0 CFBundleShortVersionString=0.0.0; do
    plutil -insert "${pair%%=*}" -string "${pair#*=}" "$helper/Info.plist"
  done
  # No icon in the Dock.
  plutil -insert LSUIElement -bool true "$helper/Info.plist"
  codesign --force --sign - "$into/$name.app"
done
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
