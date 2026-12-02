plugins {
    // Fetches the JDK that `jvmToolchain` names, where the machine has none.
    id("org.gradle.toolchains.foojay-resolver-convention") version "1.0.0"
}

rootProject.name = "chock"
