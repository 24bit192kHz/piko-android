#!/bin/sh
# build-rust.sh — the Rust-core build: cargo → patch bundle → patched X 12.19.1,
# the same options the phone build uses (see piko-plus-cf-audit/build.sh).
#
# Usage: build-rust.sh [morphe-cli options]   (OUT_NAME=x picks another name)
set -e
P=$(cd "$(dirname "$0")" && pwd)
A=$HOME/Downloads/android/artifacts; K=$HOME/test/piko-x/key/morphe.keystore
CLI=$HOME/test/piko-x/morphe-desktop-2.1.1-all.jar; BT=$HOME/Downloads/android/tools/android-build-tools-36.0.0/android-16
AAPT2=$HOME/test/android-sdk/build-tools/36.0.0/aapt2
O=${OUT_NAME:-X-12.19.1-piko-rust-arm64-v8a}
cd "$P"
export JAVA_HOME=/usr/lib/jvm/java-25-openjdk GITHUB_TOKEN=$(gh auth token) GITHUB_ACTOR=$(gh api user -q .login) ANDROID_HOME=$HOME/test/android-sdk

sign() { # sign in.apk out.apk
  $BT/zipalign -f -P 16 4 "$1" "$2.aligned"
  $JAVA_HOME/bin/java -cp $BT/lib/apksigner.jar:$CLI com.android.apksigner.ApkSignerTool sign --ks $K --ks-type BKS \
    --ks-provider-class org.bouncycastle.jce.provider.BouncyCastleProvider --ks-key-alias Morphe --ks-pass pass: --key-pass pass:Morphe \
    --v1-signing-enabled false --v2-signing-enabled false --v3-signing-enabled true --alignment-preserved true --out "$2" "$2.aligned" 2>&1 | grep -v WARNING || true
  rm -f "$2.aligned" "$2.idsig"
  $BT/zipalign -c -P 16 4 "$2"
}

# 0. What both apps share, regenerated from the Android sources (settings,
#    settings screen, strings, the core's config keys): see scripts/gen-platforms.py.
echo "== gen-platforms"
python3 "$P/scripts/gen-platforms.py"

# 1. The Rust core (libpiko_core.so) for the ABIs X ships native code for.
for ABI in arm64-v8a armeabi-v7a; do
  echo "== cargo: building the core for $ABI"
  (cd "$P/core" && cargo ndk -t $ABI -P 26 -o "$P/core/out" build --release --features bundled-sqlite)
  SO="$P/core/out/$ABI/libpiko_core.so"
  [ -f "$SO" ] || { echo "cargo did not produce $SO"; exit 1; }
  install -D "$SO" "$P/patches/src/main/resources/twitter/native/lib/$ABI/libpiko_core.so"
  echo "   $(du -h "$SO" | cut -f1) $SO"
done

# 2. The patch bundle (the .so rides along as a patch resource).
echo "== gradle: building the patch bundle"
(./gradlew :patches:buildAndroid --no-daemon -q --max-workers=16) > gradle.log 2>&1 || { tail -30 gradle.log; exit 1; }
MPP=$(ls -t patches/build/libs/patches-*.mpp | grep -v -e sources -e javadoc | head -1)
echo "   $MPP"

# 3. Patch X, the same options as the phone build.
echo "== morphe: patching X 12.19.1"
$JAVA_HOME/bin/java -Xmx4g -jar $CLI patch -p "$MPP" -e "Bring back twitter" -d "Dynamic color" \
  -e "Custom emoji font" -O "bundledFontPath=\"$A/apple-emoji/apple-color-emoji-96.ttf\"" -e "Spoof client version" "$@" \
  --striplibs=arm64-v8a --keystore=$K --keystore-entry-alias=Morphe --keystore-password= --keystore-entry-password=Morphe \
  -r "$O.result.json" -o "$O.raw.apk" "$A/X-12.19.1-release.0-universal.apkm" > "$O.log" 2>&1
grep -E "SEVERE|ERROR" "$O.log" && exit 1
grep -q "Rust decision core" "$O.log" || echo "   warning: Rust decision core patch did not apply (see $O.log)"

# 4. Store every dex and native library uncompressed (ART runs them from the
#    APK; extractNativeLibs=false requires it), and sign.
python3 -I "$P/scripts/store-natives.py" "$O.raw.apk" "$O.stored.apk" && mv "$O.stored.apk" "$O.raw.apk"
sign "$O.raw.apk" "$O.apk"
rm -f "$O.raw.apk"

# 5. Check the .so landed stored and aligned.
unzip -v "$O.apk" | grep libpiko_core | grep -q Stored || { echo "libpiko_core.so is not stored: $O.apk"; exit 1; }
unzip -p "$O.apk" lib/arm64-v8a/libpiko_core.so > /dev/null || exit 1

echo "built $(du -h "$O.apk" | cut -f1) $(pwd)/$O.apk ($(grep -c 'Applied:' "$O.log") patches)"
