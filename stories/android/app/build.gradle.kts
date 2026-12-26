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
option("build")?.let { layout.buildDirectory = file(it) }
// `components` and `modules` mean something else inside dependencies { }.
val componentModule = option("module")?.let { path ->
    rootProject.allprojects.find { it.projectDir.canonicalPath == path }
        ?: error("${rootDir.path} has no module in $path. Include it in the settings file")
}

// Compile against the same SDK as the components.
componentModule?.let { evaluationDependsOn(it.path) }
val library = componentModule?.extensions?.findByType(LibraryExtension::class.java)

android {
    namespace = "dev.whit.stories"
    if (library == null) {
        compileSdk = 36
    } else {
        // A minor level such as 37.1 or an extension level is a platform of
        // its own, which the components may be the only ones to have.
        compileSdk = library.compileSdk
        compileSdkMinor = library.compileSdkMinor
        compileSdkExtension = library.compileSdkExtension
        library.compileSdkPreview?.let { compileSdkPreview = it }
    }
    defaultConfig {
        applicationId = "dev.whit.stories"
        minSdk = maxOf(29, library?.defaultConfig?.minSdk ?: 0)
        targetSdk = 36
        versionCode = 1
        versionName = "1"
    }
    // Your own build chooses its build tools.
    if (componentModule == null) buildToolsVersion = "36.0.0"
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    // Kotlin directories, as AGP 9 compiles no Kotlin in the Java ones.
    sourceSets.getByName("main").kotlin.directories +=
        option("stories")?.split(File.pathSeparator) ?: listOf("../sample")
}
tasks.withType<KotlinCompilationTask<*>>().configureEach {
    (compilerOptions as? KotlinJvmCompilerOptions)?.jvmTarget = JvmTarget.JVM_17
    // The stories are also a Rust package, whose build products are not
    // sources. The launcher skips the same directories.
    (this as? PatternFilterable)?.exclude("**/target/**", "**/build/**", "**/.*/**")
}

dependencies {
    // The oldest versions that the app works with. Newer ones in your build win.
    implementation("androidx.activity:activity-compose:1.9.0")
    implementation("androidx.compose.foundation:foundation:1.7.0")
    if (componentModule != null) {
        implementation(project(componentModule.path))
    } else {
        implementation(platform("androidx.compose:compose-bom:2025.09.00"))
        implementation("androidx.compose.material3:material3")
    }
}
