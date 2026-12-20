import net.ltgt.gradle.errorprone.errorprone

plugins {
    id("ostrel.java-conventions")
    id("com.google.protobuf")
    `java-test-fixtures`
}

val libs = versionCatalogs.named("libs")

val gatewayProto = rootProject.layout.projectDirectory.file("../../proto/ostrel/gateway/v1/gateway.proto")

val wireProtos = tasks.register<Sync>("wireProtos") {
    description = "The gateway proto with the Java options of the wire package, which is internal to the SDK."
    from(gatewayProto) {
        filter { line ->
            if (line.startsWith("package ")) {
                line + "\noption java_package = \"io.github.naharoo.ostrel.sdk.wire\";\noption java_multiple_files = true;"
            } else {
                line
            }
        }
    }
    // The filter above is code Gradle cannot hash: name what it does, so a changed filter reruns the copy.
    inputs.property("rewrites", "java_package, java_multiple_files")
    into(layout.buildDirectory.dir("wire-protos/ostrel/gateway/v1"))
}

dependencies {
    api(libs.findLibrary("protobuf-java").get())
    implementation(platform(libs.findLibrary("netty-bom").get()))
    implementation(platform(libs.findLibrary("grpc-bom").get()))
    implementation(libs.findLibrary("grpc-netty").get())
    implementation(libs.findLibrary("grpc-stub").get())
    implementation(libs.findLibrary("grpc-protobuf").get())
    implementation("io.netty:netty-codec-http2")
    implementation("io.netty:netty-handler")
    implementation("io.netty:netty-transport")
    implementation(platform(libs.findLibrary("opentelemetry-bom").get()))
    implementation("io.opentelemetry:opentelemetry-api")
    testImplementation(platform(libs.findLibrary("opentelemetry-bom").get()))
    testImplementation("io.opentelemetry:opentelemetry-sdk")
    testImplementation("io.opentelemetry:opentelemetry-sdk-testing")
    testFixturesApi(libs.findLibrary("protobuf-java").get())
    testImplementation(platform(libs.findLibrary("netty-bom").get()))
    testImplementation("io.netty:netty-codec-http2")
    testImplementation("io.netty:netty-handler")
    testImplementation("io.netty:netty-transport")
}

val exampleContract = tasks.register<Sync>("exampleContractDescriptor") {
    description = "The descriptor set of the example contract the conformance driver serves, as the code generation wrote it."
    from(rootProject.layout.projectDirectory.dir("../../crates/ostrel-codegen/tests/golden/java/io/acme/orders")) {
        include("AcmeOrdersV1Descriptor.java")
    }
    into(layout.buildDirectory.dir("generated/example-contract/io/acme/orders"))
}

sourceSets {
    create("conformance") {
        java.srcDir(layout.buildDirectory.dir("generated/example-contract"))
        compileClasspath += sourceSets.main.get().output + sourceSets.main.get().compileClasspath
        runtimeClasspath += output + compileClasspath + sourceSets.main.get().runtimeClasspath
    }
    main {
        proto {
            srcDir(files(layout.buildDirectory.dir("wire-protos")).builtBy(wireProtos))
        }
    }
}

protobuf {
    protoc {
        artifact = "com.google.protobuf:protoc:${libs.findVersion("protobuf").get().requiredVersion}"
    }
    plugins {
        create("grpc") {
            artifact = "io.grpc:protoc-gen-grpc-java:${libs.findVersion("grpc").get().requiredVersion}"
        }
    }
    generateProtoTasks {
        all().configureEach {
            dependsOn(wireProtos)
            plugins {
                create("grpc")
            }
        }
    }
}

tasks.withType<JavaCompile>().configureEach {
    options.errorprone {
        disableWarningsInGeneratedCode = true
        excludedPaths = ".*/build/generated/.*"
    }
}

tasks.javadoc {
    exclude("io/github/naharoo/ostrel/sdk/wire/**")
}

tasks.jacocoTestReport {
    classDirectories.setFrom(
        files(classDirectories.files.map { fileTree(it) { exclude("io/github/naharoo/ostrel/sdk/wire/**") } })
    )
}

tasks.named("compileConformanceJava") {
    dependsOn(exampleContract)
}

val sdkVersion = project.version.toString()

tasks.processResources {
    inputs.property("version", sdkVersion)
    filesMatching("**/sdk.properties") { expand("version" to sdkVersion) }
}

val conformanceDriver = tasks.register("conformanceDriver") {
    group = "verification"
    description = "Writes build/conformance/driver.sh, the driver of the protocol conformance harness, and builds what it runs."
    val classes = sourceSets["conformance"].runtimeClasspath
    val script = layout.buildDirectory.file("conformance/driver.sh")
    dependsOn(tasks.named("conformanceClasses"))
    inputs.files(classes)
    outputs.file(script)
    doLast {
        val file = script.get().asFile
        file.parentFile.mkdirs()
        file.writeText("#!/bin/sh\nexec java -cp '" + classes.asPath + "' io.github.naharoo.ostrel.sdk.ConformanceDriver\n")
        file.setExecutable(true)
    }
}

dependencies { "testImplementation"(sourceSets["conformance"].output) }
