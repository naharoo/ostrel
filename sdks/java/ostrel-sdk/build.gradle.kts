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
        // protoc refuses `Identity` as written: it reserves the name `attributes` and declares a field of that
        // name. A reserved name changes no byte on the wire, so the copy drops the reservation.
        // TEMPORARY: remove the `reserved "attributes";` rewrite once the corrected gateway.proto lands.
        filter { line ->
            when {
                line.startsWith("package ") ->
                    line + "\noption java_package = \"io.github.naharoo.ostrel.sdk.wire\";\noption java_multiple_files = true;"
                line.trim() == "reserved \"attributes\";" -> ""
                else -> line
            }
        }
    }
    // The filters above are code Gradle cannot hash: name what they do, so a changed filter reruns the copy.
    inputs.property("rewrites", "java_package, java_multiple_files, reserved-attributes-dropped")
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
    testFixturesApi(libs.findLibrary("protobuf-java").get())
    testImplementation(platform(libs.findLibrary("netty-bom").get()))
    testImplementation("io.netty:netty-codec-http2")
    testImplementation("io.netty:netty-handler")
    testImplementation("io.netty:netty-transport")
}

sourceSets {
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

val sdkVersion = project.version.toString()

tasks.processResources {
    inputs.property("version", sdkVersion)
    filesMatching("**/sdk.properties") { expand("version" to sdkVersion) }
}
