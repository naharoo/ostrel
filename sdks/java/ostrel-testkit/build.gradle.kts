plugins {
    id("ostrel.java-conventions")
}

val libs = versionCatalogs.named("libs")

dependencies {
    api(project(":ostrel-sdk"))
    implementation(libs.findLibrary("testcontainers").get())
}
