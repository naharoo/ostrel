plugins {
    `kotlin-dsl`
}

repositories {
    gradlePluginPortal()
    mavenCentral()
}

dependencies {
    implementation("com.diffplug.spotless:spotless-plugin-gradle:8.12.0")
    implementation("net.ltgt.gradle:gradle-errorprone-plugin:5.2.0")
    implementation("com.github.jk1:gradle-license-report:3.1.6")
    implementation("com.google.protobuf:protobuf-gradle-plugin:0.10.1")
}
