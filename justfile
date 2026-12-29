# Run the desktop app. Narrow the window for the phone layout.
desktop:
    cargo run

# Every test, with the ones that need libmpv and ffmpeg.
test:
    cargo test -- --include-ignored --skip shots

# Draw every screen to target/shots.
shots:
    cargo test shots -- --ignored

# Build a release APK in android/app/build/outputs/apk/release.
apk: _android-env
    #!/usr/bin/env bash
    set -euo pipefail
    export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
    ./android/gradlew -p android assembleRelease

# Build the Android app and install it on every connected adb device.
android abis="arm64-v8a": _android-env
    #!/usr/bin/env bash
    set -euo pipefail
    export ANDROID_HOME="${ANDROID_HOME:-/opt/android-sdk}"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"
    ./android/gradlew -p android assembleDebug -PrustAbis={{abis}}
    for serial in $(adb devices | awk 'NR > 1 && $2 == "device" { print $1 }'); do
        adb -s "$serial" install -r android/app/build/outputs/apk/debug/app-debug.apk
    done

_android-env:
    rustup target add aarch64-linux-android x86_64-linux-android
