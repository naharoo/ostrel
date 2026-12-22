import net.ltgt.gradle.errorprone.errorprone

plugins {
    id("ostrel.java-conventions")
    id("com.google.protobuf")
}

val libs = versionCatalogs.named("libs")

dependencies {
    implementation(project(":ostrel-sdk"))
    implementation(libs.findLibrary("protobuf-java").get())
}

val contractProtos = tasks.register<Sync>("contractProtos") {
    description = "The example contract and the options it imports, laid out as protoc resolves their imports."
    val protoRoot = rootProject.layout.projectDirectory.dir("../../proto")
    from(protoRoot.file("examples/acme/orders/v1/orders.proto")) { into("acme/orders/v1") }
    from(protoRoot.file("ostrel/options.proto")) { into("ostrel") }
    into(layout.buildDirectory.dir("contract-protos"))
}

val contractStubs = tasks.register<Sync>("contractStubs") {
    description = "The stubs the code generation wrote for the example contract, which the fixtures call through."
    from(rootProject.layout.projectDirectory.dir("../../crates/ostrel-codegen/tests/golden/java/io/acme/orders"))
    into(layout.buildDirectory.dir("generated/contract-stubs/io/acme/orders"))
}

sourceSets {
    main {
        java.srcDir(layout.buildDirectory.dir("generated/contract-stubs"))
        proto {
            srcDir(files(layout.buildDirectory.dir("contract-protos")).builtBy(contractProtos))
        }
    }
}

tasks.compileJava {
    dependsOn(contractStubs)
}

protobuf {
    protoc {
        artifact = "com.google.protobuf:protoc:${libs.findVersion("protobuf").get().requiredVersion}"
    }
}

tasks.withType<JavaCompile>().configureEach {
    options.errorprone {
        disableWarningsInGeneratedCode = true
        excludedPaths = ".*/build/generated/.*"
    }
}

// The stubs the code generation wrote carry no doc comments, so the javadoc is of the sources people write.
tasks.javadoc {
    setSource(fileTree("src/main/java"))
}

val matrixFixtureLibrary = tasks.register<Sync>("matrixFixtureLibrary") {
    description = "The jar of the fixtures and every jar it runs on, in one directory under this project."
    from(tasks.jar)
    from(configurations.runtimeClasspath)
    into(layout.buildDirectory.dir("matrix-lib"))
}

val matrixFixtures = tasks.register("matrixFixtures") {
    group = "build"
    description = "Writes the two executables the cross-language matrix runs, fixtures/caller and fixtures/responder, and builds what they run."
    val launchers = mapOf(
        "caller" to "io.github.naharoo.ostrel.fixtures.CallerFixture",
        "responder" to "io.github.naharoo.ostrel.fixtures.ResponderFixture",
    )
    dependsOn(matrixFixtureLibrary)
    inputs.property("launchers", launchers)
    outputs.files(launchers.keys.map { layout.projectDirectory.file(it) })
    doLast {
        launchers.forEach { (role, main) ->
            val file = layout.projectDirectory.file(role).asFile
            file.writeText(
                listOf(
                    "#!/bin/sh",
                    "here=\$(cd \"\$(dirname \"\$0\")\" && pwd)",
                    "exec \"\${JAVA_HOME:+\$JAVA_HOME/bin/}java\" -cp \"\$here/build/matrix-lib/*\" $main \"\$@\"",
                ).joinToString("\n", postfix = "\n"),
            )
            file.setExecutable(true)
        }
    }
}
