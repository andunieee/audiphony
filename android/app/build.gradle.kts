import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
}

/** The ABIs to build the Rust library for: `-PrustAbis=arm64-v8a,x86_64` adds the emulator's. */
val rustAbis = (findProperty("rustAbis") as String? ?: "arm64-v8a").split(',').map { it.trim() }

/** The latest v* git tag, without the v. */
val appVersion = System.getenv("VERSION")?.takeIf { it.isNotBlank() } ?: providers.exec {
    workingDir = rootProject.projectDir
    commandLine("git", "describe", "--tags", "--abbrev=0", "--match", "v*")
    isIgnoreExitValue = true
}.standardOutput.asText.get().trim().removePrefix("v").ifEmpty { "0.0.0" }

android {
    namespace = "dev.audiphony.app"
    compileSdk {
        version = release(36) {
            minorApiLevel = 1
        }
    }

    defaultConfig {
        applicationId = "dev.audiphony.app"
        minSdk = 26
        targetSdk = 36
        versionName = appVersion
        // 0.1.2 -> 1002, 1.4.7 -> 1004007
        versionCode = appVersion.split(".").map { it.toInt() }
            .let { it[0] * 1_000_000 + it[1] * 1_000 + it[2] }.coerceAtLeast(1)
        ndk {
            abiFilters += rustAbis
        }
    }

    packaging {
        // Compressed in the APK and extracted on install: the library is most of the download.
        jniLibs.useLegacyPackaging = true
    }

    // Signed with ANDROID_KEYSTORE* from the environment, else android/keystore.properties, else the shared
    // ~/android-release/signing.properties, else the debug key.
    fun secret(name: String) =
        (System.getenv(name) ?: findProperty(name) as String?)?.takeIf { it.isNotBlank() }
    val signingProperties = secret("ANDROID_SIGNING_PROPERTIES")?.let { file(it) }
        ?: listOf(
            rootProject.file("keystore.properties"),
            file(System.getProperty("user.home")).resolve("android-release/signing.properties"),
        ).firstOrNull { it.isFile }
    val shared = signingProperties?.takeIf { it.isFile }?.let { propertiesFile ->
        Properties().apply { propertiesFile.inputStream().use { load(it) } }
    }
    val releaseKeystore = secret("ANDROID_KEYSTORE") ?: shared?.getProperty("storeFile")
    if (releaseKeystore != null) {
        val storePassword = secret("ANDROID_KEYSTORE_PASSWORD")
            ?: shared?.getProperty("storePassword")
            ?: error("$releaseKeystore is set but neither ANDROID_KEYSTORE_PASSWORD nor the signing properties file has the password")
        signingConfigs.create("release") {
            storeFile = file(releaseKeystore)
            this.storePassword = storePassword
            keyAlias = secret("ANDROID_KEY_ALIAS") ?: shared?.getProperty("keyAlias") ?: "audiphony"
            // PKCS12 keystores use one password for the store and the key; JKS may have a separate one.
            keyPassword = secret("ANDROID_KEY_PASSWORD") ?: shared?.getProperty("keyPassword") ?: storePassword
        }
    }

    val appSigningConfig = signingConfigs.getByName(if (releaseKeystore != null) "release" else "debug")
    buildTypes {
        debug {
            signingConfig = appSigningConfig
        }
        release {
            isMinifyEnabled = false
            signingConfig = appSigningConfig
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

tasks.register<Exec>("buildRustLibrary") {
    workingDir("../..")
    val androidHome = System.getenv("ANDROID_HOME") ?: System.getenv("ANDROID_SDK_ROOT") ?: ""
    environment("ANDROID_HOME", androidHome)
    environment("ANDROID_NDK_HOME", System.getenv("ANDROID_NDK_HOME") ?: "")
    // The newest platform installed: a build script of a dependency reads its android.jar.
    val jar = File("$androidHome/platforms").listFiles()?.filter { File(it, "android.jar").isFile }
        ?.maxByOrNull { it.name.substringAfter("android-").substringBefore('.').toIntOrNull() ?: 0 }
    if (jar != null) environment("ANDROID_JAR", "${jar}/android.jar")
    commandLine(listOf("cargo", "ndk", "-o", "android/app/build/rustJniLibs/", "--platform", "26") +
        rustAbis.flatMap { listOf("-t", it) } +
        listOf("build", "--lib", "--release"))
}

tasks.register<Sync>("copyRustLibrary") {
    dependsOn("buildRustLibrary")
    from(layout.buildDirectory.dir("rustJniLibs")) {
        include(rustAbis.map { "$it/libaudiphony.so" })
    }
    into("src/main/jniLibs")
}

tasks.named("preBuild") {
    dependsOn("copyRustLibrary")
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.youtubedl.android)
}
