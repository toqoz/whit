plugins {
    id("com.android.library")
    id("dev.whit.build")
    id("org.jetbrains.kotlin.plugin.compose")
}

val catalog = rootProject.layout.projectDirectory.dir("../..")
val repository = catalog.dir("../..")

// The manual comparison and fixed preview share sources with the JVM contract tests.
abstract class ManualSources : Sync() {
    @get:OutputDirectory abstract val output: DirectoryProperty
}
val manual = tasks.register<ManualSources>("manual") {
    from(catalog.file("kotlin/ManualDirectory.kt"))
    from(catalog.file("kotlin/FieldsFixture.kt"))
    output.set(layout.buildDirectory.dir("generated/manual"))
    into(output)
}
androidComponents.onVariants { it.sources.kotlin!!.addGeneratedSourceDirectory(manual, ManualSources::output) }
kotlin { compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) }
android {
    namespace = "dev.whit.catalog.core"
    compileSdk = 36
    defaultConfig { minSdk = 26 }
    buildFeatures { compose = true }
    sourceSets.named("main") {
        kotlin.directories += listOf(
            repository.dir("query/kotlin/src/main/kotlin/whit/query").asFile.path,
            repository.dir("query/kotlin/src/main/compose/whit/query").asFile.path,
        )
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

whit {
    manifestPath.set(catalog.file("Cargo.toml"))
    cliManifest.set(repository.file("Cargo.toml"))
    locked.set(true)
}

dependencies {
    api(platform("androidx.compose:compose-bom:2025.09.00"))
    api("androidx.compose.foundation:foundation")
    api("androidx.lifecycle:lifecycle-runtime-compose:2.9.2")
    api("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")
    api("net.java.dev.jna:jna:5.18.1@aar")
}
