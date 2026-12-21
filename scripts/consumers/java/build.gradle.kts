plugins {
    application
}

// What the harness gives the build: the version of the release, the staged repository of its Maven artefacts, and the
// generator of the released image (a file named protoc-gen-ostrel). The consumer declares no other source of ostrel.
val ostrelVersion = providers.gradleProperty("ostrel.version").get()
val stagedRepository = providers.gradleProperty("ostrel.staged").get()
val generator = providers.gradleProperty("ostrel.generator").get()

repositories {
    exclusiveContent {
        forRepository { maven { url = uri("file://$stagedRepository") } }
        filter { includeGroup("io.github.naharoo") }
    }
    mavenCentral()
}

dependencies {
    implementation("io.github.naharoo:ostrel-sdk:$ostrelVersion")
}

application {
    mainClass = "consumer.App"
}

val stubs = layout.buildDirectory.dir("generated/stubs")

// The stubs are written by protoc: the messages by its own Java generator, the operations by the generator of the
// release, which is the plugin the harness names.
val generateStubs = tasks.register<Exec>("generateStubs") {
    val contract = layout.projectDirectory.dir("contract")
    inputs.dir(contract)
    outputs.dir(stubs)
    doFirst {
        delete(stubs)
        stubs.get().asFile.mkdirs()
    }
    commandLine(
        "protoc",
        "-I${contract.asFile}",
        "--plugin=protoc-gen-ostrel=$generator",
        "--java_out=${stubs.get().asFile}",
        "--ostrel_out=lang=java,java_package=consumer.words.v1:${stubs.get().asFile}",
        "${contract.asFile}/consumer/words/v1/words.proto",
    )
}

sourceSets.main {
    java.srcDir(stubs)
}

tasks.compileJava {
    dependsOn(generateStubs)
}

tasks.register("consumerClasspath") {
    dependsOn(tasks.classes)
    val classpath = sourceSets.main.map { it.runtimeClasspath.asPath }
    val target = layout.buildDirectory.file("consumer.classpath")
    doLast { target.get().asFile.writeText(classpath.get()) }
}
