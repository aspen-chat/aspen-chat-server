// The Android Gradle plugin and Kotlin the Capacitor app (`client/packages/mobile/android`) builds
// with, so the two share one Gradle and one cache.
plugins {
    id("com.android.application") version "8.13.0" apply false
    id("org.jetbrains.kotlin.android") version "2.4.21" apply false
}
