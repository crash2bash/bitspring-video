import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// The version given out is told to a release, as on the Mac (scripts/android/release.sh):
// BSV_MARKETING_VERSION=1.2. Anything else is a build for trying, under the core's own number.
val marketingVersion = System.getenv("BSV_MARKETING_VERSION")?.takeIf { it.isNotBlank() } ?: "0.1.0"

// The number the system compares two builds by: 1.2.3 is 10203. BSV_ANDROID_VERSION_CODE
// says another, for a second build of the same version.
val saidNumber = System.getenv("BSV_ANDROID_VERSION_CODE")?.takeIf { it.isNotBlank() }
// One that is said and is no number is a slip of the hand, not a wish for the reckoned one.
require(saidNumber == null || (saidNumber.toIntOrNull() ?: 0) in 1..2_100_000_000) {
    "BSV_ANDROID_VERSION_CODE=$saidNumber is not a build's number"
}
val buildNumber = saidNumber?.toInt()
    ?: marketingVersion.split('.').map { it.toIntOrNull() ?: 0 }.let { parts ->
        // Two figures each for the second and third parts: past 99 two versions would share a number.
        require(parts.size <= 3 && parts.drop(1).all { it in 0..99 } && parts[0] in 0..9999) {
            "version $marketingVersion cannot be numbered: say BSV_ANDROID_VERSION_CODE"
        }
        parts.getOrElse(0) { 0 } * 10000 + parts.getOrElse(1) { 0 } * 100 + parts.getOrElse(2) { 0 }
    }

// The key a release is signed with is the person's own and is not in the repository:
// android/keystore.properties (storeFile, storePassword, keyAlias, keyPassword) says where it
// is. Without it a release comes out unsigned, which no device installs.
val keystore = rootProject.file("keystore.properties").takeIf { it.isFile }?.let { file ->
    Properties().apply { file.inputStream().use { load(it) } }
}

android {
    namespace = "app.bitspring.video"
    compileSdk = 36

    defaultConfig {
        applicationId = "app.bitspring.video"
        // Android 9: the oldest system the core is built for (scripts/android).
        minSdk = 28
        targetSdk = 36
        versionCode = buildNumber
        versionName = marketingVersion
        ndk {
            // Shield and the newer boxes are 64-bit; most televisions run 32-bit programs.
            abiFilters += listOf("arm64-v8a", "armeabi-v7a")
        }
    }

    signingConfigs {
        if (keystore != null) {
            create("release") {
                storeFile = rootProject.file(keystore.getProperty("storeFile"))
                storePassword = keystore.getProperty("storePassword")
                keyAlias = keystore.getProperty("keyAlias")
                keyPassword = keystore.getProperty("keyPassword")
            }
        }
    }

    buildTypes {
        release {
            // What nothing calls is left out and the rest made smaller: the interface is
            // Compose, which is written to be built this way. What the core calls by name
            // is kept by name (proguard-rules.pro).
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // A release for trying only (scripts/android/release.sh --test) is signed with
            // the key every debugging build is, so that it installs; it is not one to give out.
            signingConfig = signingConfigs.findByName("release")
                ?: signingConfigs.getByName("debug").takeIf { System.getenv("BSV_ANDROID_TEST_SIGNING") == "1" }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }
}

dependencies {
    // Compose's foundations only: every control is drawn by the player itself, in its own
    // porcelain and slate, so no ready-made set of television components is brought in.
    implementation(platform("androidx.compose:compose-bom:2025.05.00"))
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.activity:activity-compose:1.10.1")
}
