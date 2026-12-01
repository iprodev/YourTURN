plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The app version follows the Rust crate (../Cargo.toml) unless VERSION_NAME is set.
val cargoVersion: String = rootProject.file("../Cargo.toml").readLines()
    .first { it.startsWith("version = ") }
    .substringAfter('"').substringBefore('"')
val appVersion: String = providers.environmentVariable("VERSION_NAME").orNull ?: cargoVersion
val versionNumbers = appVersion.substringBefore('-').split('.').map { it.toIntOrNull() ?: 0 }

// Release signing comes from environment variables (see docs). Without them the
// release build is signed with the debug key so it can still be installed.
val keystoreFile = providers.environmentVariable("ANDROID_KEYSTORE_FILE").orNull

android {
    namespace = "dev.iprodev.yourturn"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    defaultConfig {
        applicationId = "dev.iprodev.yourturn"
        minSdk = 26
        targetSdk = 36
        versionCode = versionNumbers[0] * 10000 + versionNumbers.getOrElse(1) { 0 } * 100 + versionNumbers.getOrElse(2) { 0 }
        versionName = appVersion
    }

    // One APK per ABI plus a universal APK that runs everywhere.
    splits {
        abi {
            isEnable = true
            reset()
            include("arm64-v8a", "armeabi-v7a", "x86_64")
            isUniversalApk = true
        }
    }

    val releaseSigning = if (keystoreFile != null && file(keystoreFile).exists()) {
        signingConfigs.create("release") {
            storeFile = file(keystoreFile)
            storePassword = providers.environmentVariable("ANDROID_KEYSTORE_PASSWORD").orNull
            keyAlias = providers.environmentVariable("ANDROID_KEY_ALIAS").orNull
            keyPassword = providers.environmentVariable("ANDROID_KEY_PASSWORD").orNull
        }
    } else {
        null
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // The debug key is created automatically when needed.
            signingConfig = releaseSigning ?: signingConfigs.getByName("debug")
        }
    }

    buildFeatures {
        compose = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    packaging {
        jniLibs {
            useLegacyPackaging = false
            // The engine is built for arm64-v8a, armeabi-v7a and x86_64 only;
            // drop other ABIs that libraries bring along.
            excludes += listOf("lib/x86/**", "lib/mips/**", "lib/mips64/**", "lib/riscv64/**")
        }
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.11.01")
    implementation(composeBom)
    implementation("androidx.core:core-ktx:1.19.1")
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-ktx:2.11.1")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
}

// ---------------------------------------------------------------------------
// Builds the Rust TURN engine (android/native) for every ABI with cargo-ndk.
// Needs Rust, the Android targets and cargo-ndk (see docs/GUIDE.fa.md).
// Skip with -PskipRust when the libraries in src/main/jniLibs are up to date.
// ---------------------------------------------------------------------------
val rustAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64")
val jniLibsDir = layout.projectDirectory.dir("src/main/jniLibs")

val buildRust = tasks.register<Exec>("buildRust") {
    group = "build"
    description = "Builds libyourturn_android.so for all ABIs with cargo-ndk."
    workingDir = rootProject.file("..")
    val args = mutableListOf("cargo", "ndk")
    rustAbis.forEach { args += listOf("-t", it) }
    args += listOf("-o", jniLibsDir.asFile.absolutePath, "build", "--release", "-p", "yourturn-android")
    commandLine(args)
}

if (!providers.gradleProperty("skipRust").isPresent) {
    tasks.named("preBuild") { dependsOn(buildRust) }
}
