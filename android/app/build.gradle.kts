import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

// ---------------------------------------------------------------------------
// Version: ONE source of truth — the VERSION file at the repo root.
// Format major.minor.phase[.fix], e.g. "0.2.1" (Build 1 of minor 2).
//   versionName = the file content, verbatim
//   versionCode = minor * 1000 + phase * 10 + fix   (0.2.1 -> 2010)
//   (was phase * 100 + fix through 0.1.6.2 = 602; the new scheme gives each
//    minor its own thousand-band, so 0.2.x never collides with 0.1.x)
// The Rust core bakes the same file in at compile time (build.rs -> ASTRID_VERSION),
// so the Chat card, the About screen, and the APK manifest always agree.
// ---------------------------------------------------------------------------
val astridVersion = rootProject.file("../VERSION").readText().trim()
val astridVersionParts = astridVersion.split('.')
check(astridVersionParts.size >= 3) { "VERSION must be major.minor.phase[.fix], got '$astridVersion'" }
val astridMinor = astridVersionParts[1].toInt()
val astridPhase = astridVersionParts[2].toInt()
val astridFix = astridVersionParts.getOrNull(3)?.toInt() ?: 0

val debugKeystore = rootProject.file("app/debug.keystore")

android {
    namespace = "ai.astrid.app"
    compileSdk = 36

    defaultConfig {
        applicationId = "ai.astrid.app"
        minSdk = 35
        targetSdk = 36
        versionCode = astridMinor * 1000 + astridPhase * 10 + astridFix
        versionName = astridVersion
        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    signingConfigs {
        getByName("debug") {
            if (debugKeystore.exists()) {
                storeFile = debugKeystore
                storePassword = "astrid"
                keyAlias = "astriddebug"
                keyPassword = "astrid"
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("debug") // replaced in phase 10
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    testOptions {
        unitTests {
            isIncludeAndroidResources = true
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    // Real scheduling: the Scheduler screen mirrors its rows in WorkManager.
    implementation(libs.androidx.work.runtime)
    implementation(libs.jna) {
        artifact {
            type = "aar"
        }
    }

    testImplementation(libs.kotlin.test)
    testImplementation(libs.jna.jvm)
    testImplementation(libs.androidx.compose.ui.test.junit4)
    testImplementation(libs.androidx.compose.ui.test.manifest)
    // The test-manifest AAR declares the host ComponentActivity; Robolectric
    // reads the debug merged manifest, so it has to be on this configuration.
    debugImplementation(libs.androidx.compose.ui.test.manifest)
    testImplementation(libs.robolectric)
    testImplementation(libs.androidx.test.ext.junit)
    testImplementation(libs.androidx.test.core)
    testImplementation(libs.junit4)
    testImplementation(libs.androidx.work.testing)
    testRuntimeOnly(libs.junit.vintage)
}

tasks.withType<Test>().configureEach {
    useJUnitPlatform()
    systemProperty("jna.library.path", layout.projectDirectory.dir("src/test/natives").asFile.absolutePath)
    systemProperty("astrid.version", astridVersion)
    // Maven Central rate-limits the android-all fetch; the mirror is the
    // same artifact set.
    systemProperty("robolectric.dependency.repo.url", "https://maven.aliyun.com/repository/public")
    systemProperty("robolectric.dependency.repo.id", "aliyun")
    maxHeapSize = "2g"
    // One JVM per test class: the bridge is a process-wide singleton holding
    // a real core (SQLite, threads, a 120 s approval wait). A class that
    // leaves a turn pending poisoned whichever class ran next — the failures
    // moved between runs. Isolation makes the suite deterministic.
    forkEvery = 1
}
