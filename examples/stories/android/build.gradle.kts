// AGP 9 needs Gradle 9.6 or later, and AGP 8 runs only on an earlier one.
// Stories brings Gradle for AGP 8, so this build, like that of an app, has a
// wrapper of its own: gradlew links to the one of this repository.
plugins {
    // Stories adds an app to this build, so the application plugin must be
    // here too. The build of an app has it anyway.
    id("com.android.application") version "9.5.1" apply false
    id("com.android.library") version "9.5.1" apply false
    kotlin("plugin.compose") version "2.4.21" apply false
}
