plugins {
    // Stories adds an app to this build, so the application plugin must be
    // here too. The build of an app has it anyway.
    id("com.android.application") version "8.12.3" apply false
    id("com.android.library") version "8.12.3" apply false
    kotlin("android") version "2.2.21" apply false
    kotlin("plugin.compose") version "2.2.21" apply false
}
