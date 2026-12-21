tasks.register("ready") {
    group = "verification"
    description = "The gate of the Java SDK: formatting, compilation with every lint an error, tests, coverage, javadoc and licences."
    dependsOn(subprojects.map { "${it.path}:check" })
}

subprojects {
    if (name != "fixtures") {
        pluginManager.apply("ostrel.publishing-conventions")
    }
}
