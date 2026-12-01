import org.gradle.api.tasks.Exec
import org.gradle.api.tasks.testing.Test

plugins {
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
    alias(libs.plugins.kotlin.compose) apply false
    alias(libs.plugins.aboutLibraries) apply false
}

// The Rust JNI libraries are build outputs, not sources. Make every Android
// module depend on them so a clean checkout cannot produce an APK without the
// native side. Run this from `nix develop .#android`.
val buildRust = tasks.register<Exec>("buildRust") {
    group = "build"
    description = "Build the Harmion JNI libraries for the Android ABIs"
    workingDir = rootDir
    val abis = (project.findProperty("harmionRustAbis") as String?)
        ?.split(',')
        ?.filter { it.isNotBlank() }
        ?: listOf("arm64-v8a", "x86_64")
    commandLine(listOf("bash", "scripts/build-rust.sh") + abis)
    environment("ANDROID_NDK_ROOT", System.getenv("ANDROID_NDK_ROOT") ?: "")
}

val buildRustHost = tasks.register<Exec>("buildRustHost") {
    group = "build"
    description = "Build the Harmion JNI libraries for the host JVM (unit tests)"
    workingDir = rootDir.parentFile
    commandLine(
        "cargo",
        "build",
        "-p",
        "harmion-android",
        "-p",
        "harmion-sdk-native",
        "-p",
        "harmion-folio-ffi",
    )
}

val generateFolioCore = tasks.register<Exec>("generateFolioCore") {
    group = "build"
    description = "Generate the UniFFI Kotlin bindings for Folio"
    workingDir = rootDir.parentFile
    val output = rootDir.resolve("folio/build/generated/folio-core")
    doFirst { output.deleteRecursively() }
    commandLine(
        "cargo",
        "run",
        "-q",
        "-p",
        "harmion-folio-ffi",
        "--bin",
        "uniffi-bindgen",
        "--",
        "generate",
        "--library",
        "target/debug/libfolio_core.so",
        "--language",
        "kotlin",
        "--out-dir",
        output.absolutePath,
        "--no-format",
    )
    dependsOn(buildRustHost)
}

subprojects {
    tasks.matching { it.name == "preBuild" }.configureEach {
        dependsOn(buildRust)
        if (project.name == "folio") dependsOn(generateFolioCore)
    }
    tasks.withType<Test>().configureEach {
        dependsOn(buildRustHost)
        systemProperty("java.library.path", rootProject.file("../target/debug").absolutePath)
        systemProperty("jna.library.path", rootProject.file("../target/debug").absolutePath)
    }
}
