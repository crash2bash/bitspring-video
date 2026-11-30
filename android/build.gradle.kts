// BitSpring Video for Android TV. The player itself is the Rust core (crates/androidhost),
// built by scripts/android/build-core.sh into app/src/main/jniLibs before this build runs.
plugins {
    id("com.android.application") version "9.3.1" apply false
    // The same Kotlin the Android plugin brings: the interface is written in Compose.
    id("org.jetbrains.kotlin.plugin.compose") version "2.2.10" apply false
}
