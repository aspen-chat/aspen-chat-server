plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.aspen_chat.client.gpui"
    compileSdk = 36

    defaultConfig {
        // The Capacitor app's id with `.gpui`, so the two install side by side.
        applicationId = "com.aspen_chat.client.gpui"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    sourceSets.getByName("main") {
        // GpuiActivity, the Kotlin half of `gpui_platform_android`.
        java.srcDir("../../../forks/gpui_platform_android/kotlin")
        // `libaspen_android.so` for each ABI, written here by `../build.py`.
        jniLibs.srcDir(layout.buildDirectory.dir("rust/jniLibs"))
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
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    // The Java half of GameActivity, the release `android-activity` 0.6 is written against; the
    // native glue is the crate's own.
    implementation("androidx.games:games-activity:4.4.0")
    // GameActivity extends AppCompatActivity without putting it on the compile classpath.
    implementation("androidx.appcompat:appcompat:1.7.1")
    // GpuiActivity's edge-to-edge window (`WindowCompat`).
    implementation("androidx.core:core-ktx:1.17.0")
    // The Kotlin half of the Rust TLS verifier (`rustls-platform-verifier`), at the release of
    // `rustls-platform-verifier-android` the library links, which `../build.py` reads from cargo.
    val verifierVersion = providers.gradleProperty("verifierVersion").orNull
        ?: error("-PverifierVersion is unset: build with ../build.py, which sets it")
    implementation("org.rustls:rustls-platform-verifier:$verifierVersion")
}
