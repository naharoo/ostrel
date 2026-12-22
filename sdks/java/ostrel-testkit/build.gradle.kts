import net.ltgt.gradle.errorprone.errorprone

plugins {
    id("ostrel.java-conventions")
    id("com.google.protobuf")
}

val libs = versionCatalogs.named("libs")

dependencies {
    api(project(":ostrel-sdk"))
    implementation(libs.findLibrary("testcontainers").get())
}

val exampleContractProtos = tasks.register<Sync>("exampleContractProtos") {
    description = "The example contract and the options it imports, laid out as protoc resolves their imports."
    val protoRoot = rootProject.layout.projectDirectory.dir("../../proto")
    from(protoRoot.file("examples/acme/orders/v1/orders.proto")) { into("acme/orders/v1") }
    from(protoRoot.file("ostrel/options.proto")) { into("ostrel") }
    into(layout.buildDirectory.dir("example-protos"))
}

val exampleContractStubs = tasks.register<Sync>("exampleContractStubs") {
    description = "The stubs the code generation wrote for the example contract, which the example tests call through."
    from(rootProject.layout.projectDirectory.dir("../../crates/ostrel-codegen/tests/golden/java/io/acme/orders"))
    into(layout.buildDirectory.dir("generated/example-stubs/io/acme/orders"))
}

sourceSets {
    create("example") {
        java.srcDir(layout.buildDirectory.dir("generated/example-stubs"))
        proto {
            srcDir(files(layout.buildDirectory.dir("example-protos")).builtBy(exampleContractProtos))
        }
        compileClasspath += sourceSets.main.get().output + sourceSets.main.get().compileClasspath
        runtimeClasspath += output + compileClasspath + sourceSets.main.get().runtimeClasspath
    }
}

dependencies {
    "exampleImplementation"(libs.findLibrary("protobuf-java").get())
    "exampleImplementation"(platform(libs.findLibrary("junit-bom").get()))
    "exampleImplementation"("org.junit.jupiter:junit-jupiter")
    "exampleRuntimeOnly"("org.junit.platform:junit-platform-launcher")
}

tasks.named("compileExampleJava") {
    dependsOn(exampleContractStubs)
}

tasks.register<Test>("exampleTests") {
    group = "verification"
    description = "The example tests of the test kit: a caller of the generated client against a node of the image OSTREL_IMAGE names. Needs Docker."
    testClassesDirs = sourceSets["example"].output.classesDirs
    classpath = sourceSets["example"].runtimeClasspath
    useJUnitPlatform()
    outputs.upToDateWhen { false }
    environment.remove("OSTREL_BIN")
    testLogging {
        events("passed", "failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}

protobuf {
    protoc {
        artifact = "com.google.protobuf:protoc:${libs.findVersion("protobuf").get().requiredVersion}"
    }
}

tasks.withType<JavaCompile>().matching { it.name == "compileExampleJava" }.configureEach {
    options.errorprone {
        disableWarningsInGeneratedCode = true
        excludedPaths = ".*/build/generated/.*"
    }
}
