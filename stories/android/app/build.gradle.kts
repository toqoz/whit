import com.android.build.api.dsl.LibraryExtension
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.jetbrains.kotlin.gradle.dsl.KotlinJvmCompilerOptions
import org.jetbrains.kotlin.gradle.tasks.KotlinCompilationTask

// This app runs on its own with the sample stories, or as a module that
// project.gradle adds to the build of your app. There it uses the plugins and
// the Compose version of that build.
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}
// AGP 9 compiles Kotlin itself.
if (extensions.findByName("kotlin") == null) apply(plugin = "org.jetbrains.kotlin.android")

fun option(name: String) = providers.gradleProperty("whit.$name").orNull
val componentModules = option("modules")?.split(",").orEmpty()
option("build")?.let { layout.buildDirectory = file(it) }

// Compile against the same SDK as the components.
componentModules.forEach(::evaluationDependsOn)
val libraries = componentModules.mapNotNull { project(it).extensions.findByType(LibraryExtension::class.java) }

android {
    namespace = "dev.whit.stories"
    compileSdk = libraries.mapNotNull { it.compileSdk }.maxOrNull() ?: 36
    defaultConfig {
        applicationId = "dev.whit.stories"
        minSdk = maxOf(29, libraries.mapNotNull { it.defaultConfig.minSdk }.maxOrNull() ?: 0)
        targetSdk = 35
        versionCode = 1
        versionName = "1"
    }
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets.getByName("main").java.srcDir(option("stories") ?: "../sample")
}
tasks.withType<KotlinCompilationTask<*>>().configureEach {
    (compilerOptions as? KotlinJvmCompilerOptions)?.jvmTarget = JvmTarget.JVM_17
}

dependencies {
    // The oldest versions that the app works with. Newer ones in your build win.
    implementation("androidx.activity:activity-compose:1.9.0")
    implementation("androidx.compose.foundation:foundation:1.7.0")
    componentModules.forEach { implementation(project(it)) }
    if (componentModules.isEmpty()) {
        implementation(platform("androidx.compose:compose-bom:2025.09.00"))
        implementation("androidx.compose.material3:material3")
    }
}
