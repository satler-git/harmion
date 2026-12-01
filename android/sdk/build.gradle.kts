plugins {
    alias(libs.plugins.android.library)
}

// Release builds must pin the real node signing certificate.
val releaseNodeCertSha256 = project.findProperty("harmionNodeCertSha256") as String?

android {
    namespace = "org.harmion.sdk"
    compileSdk = 37
    compileSdkMinor = 2
    buildToolsVersion = "37.0.0"

    defaultConfig {
        minSdk = 29
        consumerProguardFiles("consumer-rules.pro")
        // SHA-256 of the node app's signing certificate. Release builds must
        // pass -PharmionNodeCertSha256=<release cert digest>.
        val nodeCert =
            releaseNodeCertSha256
                ?: "4870b91c1614baa3baf71ebdb0070bf5bc7711d74d60ee1ea15ab439ca8b0992"
        buildConfigField("String", "NODE_CERT_SHA256", "\"$nodeCert\"")
    }

    buildFeatures {
        aidl = true
        buildConfig = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    publishing {
        singleVariant("release")
    }
}


dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.kotlinx.coroutines.android)
    implementation(libs.okhttp)
    testImplementation(kotlin("test"))
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20180813")
}

gradle.taskGraph.whenReady {
    val releaseRequested = allTasks.any { it.project == project && it.name.contains("Release") }
    if (releaseRequested && releaseNodeCertSha256 == null) {
        throw GradleException(
            "release builds require -PharmionNodeCertSha256=<node release cert digest>",
        )
    }
}
