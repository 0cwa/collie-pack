plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "dev.collie.pack"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.collie.pack"
        minSdk = 29
        targetSdk = 35
        versionCode = System.getenv("COLLIE_PACK_VERSION_CODE")?.toIntOrNull() ?: 1
        versionName = System.getenv("COLLIE_PACK_VERSION_NAME")?.takeIf { it.isNotBlank() } ?: "0.2.0"

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    val releaseKeystorePath = System.getenv("COLLIE_PACK_KEYSTORE_PATH")
    val releaseKeystorePassword = System.getenv("COLLIE_PACK_KEYSTORE_PASSWORD")
    val releaseKeyAlias = System.getenv("COLLIE_PACK_KEY_ALIAS")
    val releaseKeyPassword = System.getenv("COLLIE_PACK_KEY_PASSWORD")
    val anyReleaseSigningEnv = listOf(
        releaseKeystorePath,
        releaseKeystorePassword,
        releaseKeyAlias,
        releaseKeyPassword,
    ).any { !it.isNullOrBlank() }
    val allReleaseSigningEnv = listOf(
        releaseKeystorePath,
        releaseKeystorePassword,
        releaseKeyAlias,
        releaseKeyPassword,
    ).all { !it.isNullOrBlank() }

    if (anyReleaseSigningEnv && !allReleaseSigningEnv) {
        throw GradleException(
            "Incomplete release signing environment: set all of " +
                "COLLIE_PACK_KEYSTORE_PATH, COLLIE_PACK_KEYSTORE_PASSWORD, " +
                "COLLIE_PACK_KEY_ALIAS, and COLLIE_PACK_KEY_PASSWORD."
        )
    }

    signingConfigs {
        if (allReleaseSigningEnv) {
            create("release") {
                storeFile = file(releaseKeystorePath!!)
                storePassword = releaseKeystorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
                enableV1Signing = false
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (allReleaseSigningEnv) {
                signingConfig = signingConfigs.getByName("release")
            }
        }
        debug {
            isMinifyEnabled = false
        }
    }

    packaging {
        jniLibs {
            // CRITICAL: Android must extract lib*.so PIE sidecar executables into
            // applicationInfo.nativeLibraryDir so ProcessBuilder can exec() them.
            useLegacyPackaging = true
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.ktx)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.ui.graphics)
    implementation(libs.androidx.compose.ui.tooling.preview)
    implementation(libs.androidx.compose.foundation)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.material.icons.extended)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.zxing.core)

    testImplementation(libs.junit)
    testImplementation(libs.org.json)
    testImplementation(libs.kotlinx.coroutines.test)
}
