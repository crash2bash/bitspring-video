plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "app.bitspring.video"
    compileSdk = 36

    defaultConfig {
        applicationId = "app.bitspring.video"
        // Android 9: the oldest system the core is built for (scripts/android).
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            // Shield and the newer boxes are 64-bit; most televisions run 32-bit programs.
            abiFilters += listOf("arm64-v8a", "armeabi-v7a")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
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
