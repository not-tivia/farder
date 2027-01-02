#!/bin/bash
# build.sh <out.apk>: the practice messenger of phone-notes.mjs, made in the image of scripts/release/build-android.sh. For an emulator only.
set -euo pipefail; cd "$(dirname "$0")"; OUT=$(realpath -m "$1"); mkdir -p "$(dirname "$OUT")"
docker run --rm -u "$(id -u):$(id -g)" -e HOME=/tmp -v "$PWD:/src:ro" -v "$(dirname "$OUT"):/out" farder-phone-build bash -euo pipefail -c '
  T=$ANDROID_HOME/build-tools/36.0.0 J=$ANDROID_HOME/platforms/android-36/android.jar; mkdir /tmp/w; cd /tmp/w
  javac -nowarn --release 11 -cp $J -d classes /src/src/practice/messenger/*.java
  $T/d8 --lib $J --min-api 26 --output . classes/practice/messenger/*.class
  $T/aapt2 link -I $J --manifest /src/AndroidManifest.xml -o a.apk; python3 -c "import zipfile; zipfile.ZipFile(\"a.apk\", \"a\").write(\"classes.dex\")"
  $T/zipalign 4 a.apk b.apk; keytool -genkeypair -keystore k -storepass practice -alias p -keyalg RSA -validity 9999 -dname CN=practice 2>/dev/null
  $T/apksigner sign --ks k --ks-pass pass:practice --out "/out/'"$(basename "$OUT")"'" b.apk'
