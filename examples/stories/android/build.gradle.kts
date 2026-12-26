// AGP 9.5 needs Gradle 9.6 or later, which no longer runs AGP 8. Stories
// brings Gradle 9.3 for AGP 8, so this build has a wrapper of its own, as an
// app does: gradlew is a link to the wrapper of this repository.
plugins {
    // Stories adds an app to this build, so the application plugin must be
    // here too. The build of an app has it anyway.
    id("com.android.application") version "9.5.1" apply false
    id("com.android.library") version "9.5.1" apply false
    kotlin("plugin.compose") version "2.4.21" apply false
}
