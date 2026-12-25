plugins {
    kotlin("jvm") version "2.4.21"
    kotlin("plugin.compose") version "2.4.21"
    `java-library`
    `maven-publish`
}

group = "dev.whit.query"
version = "0.1.0-SNAPSHOT"
repositories { mavenCentral(); google() }

kotlin {
    compilerOptions.jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    sourceSets.main { kotlin.srcDir("src/main/compose") }
}
java {
    sourceCompatibility = JavaVersion.VERSION_17
    targetCompatibility = JavaVersion.VERSION_17
    withSourcesJar()
}
tasks.withType<Jar>().configureEach {
    metaInf { from("../../LICENSE-MIT", "../../LICENSE-APACHE") }
}
dependencies {
    api("org.jetbrains.kotlinx:kotlinx-coroutines-core-jvm:1.10.2")
    compileOnly("androidx.lifecycle:lifecycle-common-jvm:2.9.2") { isTransitive = false }
    compileOnly("androidx.lifecycle:lifecycle-runtime-desktop:2.9.2") { isTransitive = false }
    // The host provides the matching Compose runtime and foundation.
    listOf("runtime:runtime", "runtime:runtime-saveable", "foundation:foundation",
           "foundation:foundation-layout", "ui:ui", "ui:ui-unit", "ui:ui-geometry").forEach {
        compileOnly("org.jetbrains.compose.$it-desktop:1.8.2") { isTransitive = false }
    }
}

publishing {
    publications {
        create<MavenPublication>("jvm") {
            from(components["java"])
            pom {
                licenses {
                    listOf("MIT", "Apache-2.0").forEach { id ->
                        license {
                            name.set(id)
                            url.set("https://spdx.org/licenses/$id.html")
                            comments.set("MIT OR Apache-2.0, at your option.")
                        }
                    }
                }
            }
        }
    }
}

// Compile and run the examples against the public adapter API, including
// a headless Compose composition and real lifecycle state transitions.
val catalog = file("../../examples/catalog")
val generated = layout.buildDirectory.dir("generated/whit_catalog")
val nativeDir = generated.map { it.dir("lib") }
val generateCatalog by tasks.registering(Exec::class) {
    workingDir(catalog)
    commandLine("bash", "generate.sh", generated.get().asFile)
}
kotlin.sourceSets.test {
    kotlin.srcDirs(catalog.resolve("kotlin"), catalog.resolve("compose"), generated.map { it.dir("kotlin") })
}
tasks.named("compileTestKotlin") { dependsOn(generateCatalog) }
configurations.testImplementation { extendsFrom(configurations.compileOnly.get()) }
dependencies {
    listOf(
        "org.jetbrains.androidx.lifecycle:lifecycle-runtime-compose-desktop:2.9.2",
        "androidx.collection:collection-jvm:1.5.0",
        "androidx.arch.core:core-common:2.2.0",
        "androidx.annotation:annotation-jvm:1.9.1",
        "org.jetbrains.kotlinx:atomicfu-jvm:0.27.0",
        "org.jetbrains.kotlinx:kotlinx-coroutines-swing:1.10.2",
        "net.java.dev.jna:jna:5.18.1"
    ).forEach { testImplementation(it) { isTransitive = false } }
}
// The checks are programs that run below, so the test task has nothing to find.
tasks.test { failOnNoDiscoveredTests = false }
listOf("MainKt", "LifecycleCheckKt").forEach { entry ->
    val runner = tasks.register<JavaExec>("run$entry") {
        dependsOn(tasks.testClasses)
        mainClass.set(entry)
        classpath = sourceSets.test.get().runtimeClasspath
        systemProperty("java.awt.headless", "true")
        systemProperty("jna.library.path", nativeDir.get().asFile.absolutePath)
    }
    tasks.check { dependsOn(runner) }
}

// rememberUsing needs Compose 1.10 for retain, newer than the rest of the
// adapter, so it is compiled and checked apart and is not in the jar.
val retain by sourceSets.creating {
    compileClasspath += sourceSets.main.get().output
    runtimeClasspath += sourceSets.main.get().output
}
kotlin.sourceSets.named("retain") { kotlin.srcDirs("src/main/retain", "src/retain/kotlin") }
dependencies {
    listOf("runtime", "runtime-retain").forEach {
        "retainImplementation"("androidx.compose.runtime:$it-desktop:1.10.0")
    }
    "retainImplementation"("org.jetbrains.kotlinx:kotlinx-coroutines-core-jvm:1.10.2")
}
val runRetainCheck by tasks.registering(JavaExec::class) {
    mainClass.set("RetainCheckKt")
    classpath = retain.runtimeClasspath
}
tasks.check { dependsOn(runRetainCheck) }

// Types into a real Compose field, which needs Skia. Not in the jar either.
val fields by sourceSets.creating {
    compileClasspath += sourceSets.main.get().output
    runtimeClasspath += sourceSets.main.get().output
}
dependencies {
    val os = if (System.getProperty("os.name").startsWith("Mac")) "macos" else "linux"
    val arch = if (System.getProperty("os.arch") == "aarch64") "arm64" else "x64"
    "fieldsImplementation"("org.jetbrains.compose.foundation:foundation-desktop:1.8.2")
    "fieldsImplementation"("org.jetbrains.compose.ui:ui-test-desktop:1.8.2")
    "fieldsRuntimeOnly"("org.jetbrains.skiko:skiko-awt-runtime-$os-$arch:0.9.4.2")
}
val runFieldCheck by tasks.registering(JavaExec::class) {
    mainClass.set("FieldCheckKt")
    classpath = fields.runtimeClasspath
    systemProperty("java.awt.headless", "true")
}
tasks.check { dependsOn(runFieldCheck) }
