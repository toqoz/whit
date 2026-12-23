plugins {
    id("com.android.application") version "8.12.3"
    id("com.android.library") version "8.12.3" apply false
    kotlin("android") version "2.2.21"
    kotlin("plugin.compose") version "2.2.21"
}

android {
    namespace = "dev.whit.catalog"
    compileSdk = 36
    defaultConfig {
        applicationId = "dev.whit.catalog"
        // Keep transitive JNI libraries (including JNA) on the same ABIs as Rust.
        ndk { abiFilters += providers.gradleProperty("whitAbis").get().split(',') }
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "1.0"
    }
    buildFeatures { compose = true }
    sourceSets.getByName("debug").java.srcDir("../../../../tracing/android/src")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Keep Rust names and line tables in the installed app for the Debug LogBox.
androidComponents.onVariants(androidComponents.selector().withBuildType("debug")) {
    it.packaging.jniLibs.keepDebugSymbols.add("**/libwhit_catalog.so")
}

kotlin {
    compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    sourceSets.named("main") { kotlin.srcDirs("../../../../restore/kotlin/src/main/kotlin", "../../../../canvas/kotlin") }
}
dependencies {
    testImplementation("junit:junit:4.13.2")
    implementation(project(":core"))
    implementation(platform("androidx.compose:compose-bom:2025.09.00"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui-tooling-preview")
    debugImplementation("androidx.compose.ui:ui-tooling")
}
