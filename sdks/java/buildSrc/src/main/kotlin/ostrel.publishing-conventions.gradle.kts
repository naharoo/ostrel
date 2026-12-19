import org.gradle.api.publish.maven.tasks.PublishToMavenRepository

plugins {
    `java-library`
    `maven-publish`
    signing
}

val repository = "https://github.com/naharoo/ostrel"

val descriptions = mapOf(
    "ostrel-sdk" to "The Java SDK of Ostrel, an RPC gateway: call and serve operations by name.",
    "ostrel-testkit" to "The test kit of the Java SDK of Ostrel: a node of the released image, started for a test.",
)

tasks.withType<AbstractArchiveTask>().configureEach {
    isPreserveFileTimestamps = false
    isReproducibleFileOrder = true
}

tasks.jar {
    from(rootProject.file("../../LICENSE")) { into("META-INF") }
    manifest {
        attributes(
            "Implementation-Title" to project.name,
            "Implementation-Version" to project.version.toString(),
        )
    }
}

publishing {
    publications {
        create<MavenPublication>("maven") {
            from(components["java"])
            pom {
                name = "${project.group}:${project.name}"
                description = descriptions.getValue(project.name)
                url = repository
                licenses {
                    license {
                        name = "The Apache License, Version 2.0"
                        url = "https://www.apache.org/licenses/LICENSE-2.0.txt"
                    }
                }
                developers {
                    developer {
                        id = "naharoo"
                        name = "naharoo"
                        url = "https://github.com/naharoo"
                    }
                }
                scm {
                    connection = "scm:git:git://github.com/naharoo/ostrel.git"
                    developerConnection = "scm:git:ssh://github.com:naharoo/ostrel.git"
                    url = repository
                }
            }
        }
    }
    repositories {
        maven {
            name = "staging"
            url = uri(
                providers.gradleProperty("stagingDirectory")
                    .orElse(rootProject.layout.buildDirectory.dir("staging").map { it.asFile.path })
            )
        }
    }
}

signing {
    val key = providers.environmentVariable("OSTREL_SIGNING_KEY")
    val password = providers.environmentVariable("OSTREL_SIGNING_PASSWORD")
    val publishing = provider { gradle.taskGraph.allTasks.any { it is PublishToMavenRepository } }
    setRequired(publishing)
    if (key.isPresent) {
        useInMemoryPgpKeys(key.get(), password.orElse("").get())
    }
    sign(the<PublishingExtension>().publications["maven"])
}

tasks.withType<PublishToMavenRepository>().configureEach {
    doFirst {
        if (!providers.environmentVariable("OSTREL_SIGNING_KEY").isPresent) {
            throw GradleException("OSTREL_SIGNING_KEY is not set: a publication is signed or not written")
        }
    }
}
