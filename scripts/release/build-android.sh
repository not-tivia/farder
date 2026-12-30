#!/bin/bash
# Makes the Android app (an .apk) in a container.
#   scripts/release/build-android.sh [x86_64|aarch64] [output folder]     (x86_64: emulators; aarch64: phones)
# Needs Docker, Node on this computer for the pages, and Google's SDK licences accepted: LICENSES=<folder "licenses" of an Android SDK>.
# A debug build, signed with a throwaway key: to try things, not to hand out. Nothing is installed or put online. See docs/modules/phone.md.
set -e
ROOT=$(cd "$(dirname "$0")/../.." && pwd); T=${1:-x86_64}; OUT=$(realpath -m "${2:-$ROOT/target/android}"); CACHE=${CACHE:-$HOME/.cache/farder-android-build}
mkdir -p "$OUT" "$CACHE"/{cargo,target,home}
if ! docker image inspect farder-phone-build >/dev/null 2>&1; then
  W=$(mktemp -d); cp -r "${LICENSES:?the folder with the accepted SDK licences}" "$W/licenses"
  cat > "$W/Dockerfile" <<'D'
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive ANDROID_HOME=/opt/android ANDROID_SDK_ROOT=/opt/android JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake ninja-build nasm pkg-config curl ca-certificates git python3 unzip openjdk-17-jdk-headless
COPY licenses /opt/android/licenses
RUN mkdir -p /opt/android/cmdline-tools && cd /tmp && curl -sSfLO https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip && unzip -q commandlinetools-*.zip && mv cmdline-tools /opt/android/cmdline-tools/latest && rm commandlinetools-*.zip
RUN /opt/android/cmdline-tools/latest/bin/sdkmanager "platform-tools" "platforms;android-36" "build-tools;35.0.0" "build-tools;36.0.0" "ndk;28.2.13676358" >/dev/null && chmod -R a+rwX /opt/android
ENV NDK_HOME=/opt/android/ndk/28.2.13676358 ANDROID_NDK_HOME=/opt/android/ndk/28.2.13676358
D
  docker build -q -t farder-phone-build "$W"; rm -rf "$W"
fi
(cd "$ROOT/client" && npm run build)
docker run --rm -u "$(id -u):$(id -g)" ${CPUS:+--cpus $CPUS} ${MEMORY:+--memory $MEMORY} -e T="$T" -e HOME=/cache/home -e CARGO_HOME=/cache/cargo -e RUSTUP_HOME=/cache/rustup -e CARGO_TARGET_DIR=/cache/target \
  -e GRADLE_USER_HOME=/cache/gradle -e ANDROID_USER_HOME=/cache/home/.android -e CARGO_BUILD_JOBS="${JOBS:-}" -e CMAKE_POLICY_VERSION_MINIMUM=3.5 -e CMAKE_GENERATOR=Ninja -e CARGO_PROFILE_DEV_DEBUG=0 -v "$CACHE":/cache -v "$ROOT":/farder \
  -v "$(realpath "$ROOT/client/node_modules")":/node_modules:ro -w /farder/client/src-tauri farder-phone-build bash -ec '
  export PATH=/cache/cargo/bin:/cache/node/bin:$PATH
  [ -x /cache/cargo/bin/cargo ] || curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
  [ -x /cache/node/bin/node ] || { mkdir -p /cache/node; curl -sSfL https://nodejs.org/dist/v22.22.0/node-v22.22.0-linux-x64.tar.xz -o /cache/node.tar.xz; python3 -c "import tarfile; tarfile.open(\"/cache/node.tar.xz\").extractall(\"/cache/node.new\")"; mv /cache/node.new/*/* /cache/node/; }
  rustup toolchain install 1.94.1 --profile minimal --target x86_64-linux-android --target aarch64-linux-android; export RUSTUP_TOOLCHAIN=1.94.1
  # The C libraries (Opus) are built by CMake, which has to be told about the phone.
  A=x86_64; [ $T = aarch64 ] && A=arm64-v8a
  printf "set(ANDROID_ABI %s)\nset(ANDROID_PLATFORM android-24)\ninclude(%s/build/cmake/android.toolchain.cmake)\n" $A "$NDK_HOME" > /cache/$T.cmake
  export CMAKE_TOOLCHAIN_FILE_${T}_linux_android=/cache/$T.cmake
  # Gradle asks for this one too (gen/android/buildSrc/.../BuildTask.kt). That folder came from `tauri android init` and is ours since.
  mkdir -p /cache/bin; printf "#!/bin/sh\nexec node /node_modules/@tauri-apps/cli/tauri.js \"\$@\"\n" > /cache/bin/tauri; chmod +x /cache/bin/tauri; export PATH=/cache/bin:$PATH
  rm -rf gen/android/app/build/outputs gen/android/app/build/intermediates/apk gen/android/app/build/intermediates/incremental/package*
  tauri android build --ci --debug --apk --target $T --config "{\"build\":{\"beforeBuildCommand\":\"\"}}"
  find gen/android/app/build/outputs/apk -name "*.apk" -newer /cache/$T.cmake -exec cp {} /cache/farder-$T.apk \;'
cp "$CACHE/farder-$T.apk" "$OUT/"; ls -la "$OUT"
