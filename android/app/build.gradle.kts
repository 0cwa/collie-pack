import groovy.json.JsonSlurper

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "dev.collie.pack"
    compileSdk = 37

    defaultConfig {
        applicationId = "im.collie.pack"
        minSdk = 29
        targetSdk = 35
        versionCode = 4
        versionName = "0.5.0"

        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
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

/** Turns the desktop page's wording, colors, fonts and icon into Android sources, so both apps change together. */
abstract class SharedUiTask : DefaultTask() {
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val wording: RegularFileProperty
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val stylesheet: RegularFileProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.NAME_ONLY) abstract val fonts: ConfigurableFileCollection
    @get:InputFile @get:PathSensitive(PathSensitivity.NONE) abstract val icon: RegularFileProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.NAME_ONLY) abstract val translations: ConfigurableFileCollection
    @get:OutputDirectory abstract val kotlinDir: DirectoryProperty
    @get:OutputDirectory abstract val resDir: DirectoryProperty
    @get:OutputDirectory abstract val assetsDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val out = kotlinDir.get().asFile.apply { deleteRecursively(); mkdirs() }
        out.resolve("PackText.kt").writeText(textSource())
        out.resolve("PackPalette.kt").writeText(colorSource())
        val res = resDir.get().asFile.apply { deleteRecursively() }
        fonts.forEach { it.copyTo(res.resolve("font/${it.name}")) }
        icon.get().asFile.copyTo(res.resolve("drawable-nodpi/collie_icon.png"))
        val assets = assetsDir.get().asFile.apply { deleteRecursively() }
        translations.forEach { it.copyTo(assets.resolve("i18n/${it.name}")) }
    }

    private fun words(key: String) = key.split('_').joinToString("") { it.replaceFirstChar(Char::uppercase) }

    private fun textSource(): String {
        val file = wording.get().asFile.readText()
        val json = file.substring(file.indexOf("const packText = ") + "const packText = ".length, file.lastIndexOf("};") + 1)
        @Suppress("UNCHECKED_CAST")
        val groups = JsonSlurper().parseText(json) as Map<String, Map<String, String>>
        return buildString {
            append("// Generated from desktop/ui/shared.js.\npackage dev.collie.pack.ui\n\nobject PackText {\n")
            for ((group, entries) in groups) {
                append("    object ${words(group)} {\n")
                for ((key, value) in entries) {
                    val text = value.replace("{host}", "phone").replace("\\", "\\\\").replace("\"", "\\\"").replace("$", "\\$")
                    append("        val ${words(key).replaceFirstChar(Char::lowercase)} get() = tr(\"$text\")\n")
                }
                append("        operator fun get(code: String?): String? = when (code) {\n")
                for (key in entries.keys) append("            \"$key\" -> ${words(key).replaceFirstChar(Char::lowercase)}\n")
                append("            else -> null\n        }\n    }\n")
            }
            append("}\n")
        }
    }

    private fun colorSource(): String {
        val css = stylesheet.get().asFile.readText()
        fun block(from: Int): Map<String, String> {
            val start = css.indexOf(":root {", from).also { check(it >= 0) { "style.css has no :root colors" } }
            return Regex("--([a-z]+):\\s*([^;]+);").findAll(css.substring(start, css.indexOf('}', start)))
                .associate { it.groupValues[1] to it.groupValues[2].trim() }
        }
        val light = block(0)
        val dark = light + block(css.indexOf("prefers-color-scheme: dark"))
        fun palette(name: String, colors: Map<String, String>) = buildString {
            append("internal val $name = PackPalette(\n")
            for (key in light.keys) {
                var value = colors.getValue(key)
                while (value.startsWith("var(--")) value = colors.getValue(value.removePrefix("var(--").removeSuffix(")"))
                check(Regex("#[0-9a-fA-F]{6}").matches(value)) { "Unsupported color --$key: $value" }
                append("    $key = Color(0xFF${value.drop(1).uppercase()}),\n")
            }
            append(")\n")
        }
        return buildString {
            append("// Generated from desktop/ui/style.css.\npackage dev.collie.pack.ui\n\nimport androidx.compose.ui.graphics.Color\n\n")
            append("internal class PackPalette(\n${light.keys.joinToString("") { "    val $it: Color,\n" }})\n\n")
            append(palette("LightPalette", light)).append("\n").append(palette("DarkPalette", dark))
        }
    }
}

androidComponents.onVariants { variant ->
    val ui = rootDir.resolve("../desktop/ui")
    val task = tasks.register<SharedUiTask>("generate${variant.name.replaceFirstChar(Char::uppercase)}SharedUi") {
        wording.set(ui.resolve("shared.js"))
        stylesheet.set(ui.resolve("style.css"))
        fonts.from(ui.resolve("assets/manrope.ttf"), ui.resolve("assets/sora.ttf"))
        icon.set(ui.resolve("assets/collie-icon.png"))
        translations.from(fileTree(ui.resolve("i18n")) { include("*.json") })
    }
    variant.sources.java!!.addGeneratedSourceDirectory(task, SharedUiTask::kotlinDir)
    variant.sources.res!!.addGeneratedSourceDirectory(task, SharedUiTask::resDir)
    variant.sources.assets!!.addGeneratedSourceDirectory(task, SharedUiTask::assetsDir)
}
