plugins {
    id("com.android.application")
}

val repo = rootDir.parentFile
// Slint's ready-made graphics library was made with this version, and older ones
// lack a function it needs.
val rootNdk = "30.0.16248370"
val oldestAndroid = 28

/** The version of a Rust library, so the Java half always matches. */
fun locked(name: String): String =
    Regex("name = \"$name\"\\s+version = \"([^\"]+)\"").find(File(repo, "Cargo.lock").readText())!!.groupValues[1]

val version = Regex("version = \"([^\"]+)\"").find(File(repo, "Cargo.toml").readText())!!.groupValues[1]

android {
    namespace = "io.github.laughingparrot.fireknock"
    compileSdk = 36
    ndkVersion = rootNdk
    defaultConfig {
        applicationId = namespace
        minSdk = oldestAndroid
        targetSdk = 36
        // Android installs an update only if this number grows: 1.2.3 becomes 10203.
        versionCode = version.split(".").fold(0) { sum, part -> sum * 100 + part.toInt() }
        versionName = version
    }
    signingConfigs {
        // Set these to sign a release. Without them it's left unsigned.
        System.getenv("ANDROID_KEYSTORE")?.let { path ->
            create("release") {
                storeFile = file(path)
                storePassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("ANDROID_KEYSTORE_PASSWORD")
            }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("org.rustls:rustls-platform-verifier:${locked("rustls-platform-verifier-android")}")
}

// Builds the Rust code for each kind of phone. `-Pabi=x86_64` builds only one.
val kinds = mapOf("arm64-v8a" to "aarch64-linux-android", "x86_64" to "x86_64-linux-android")
val chosen = providers.gradleProperty("abi").orNull?.let { mapOf(it to kinds.getValue(it)) } ?: kinds

abstract class RustLibrary : DefaultTask() {
    @get:Input abstract val kinds: MapProperty<String, String>
    @get:Input abstract val oldest: Property<Int>
    @get:Internal abstract val ndk: DirectoryProperty
    @get:Internal abstract val sdk: DirectoryProperty
    @get:Internal abstract val repo: DirectoryProperty
    @get:OutputDirectory abstract val output: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations
    @get:Inject abstract val files: FileSystemOperations

    init {
        // Cargo knows what changed.
        outputs.upToDateWhen { false }
    }

    @TaskAction
    fun build() {
        val windows = System.getProperty("os.name").startsWith("Windows")
        val bin = ndk.dir("toolchains/llvm/prebuilt").get().asFile.listFiles()!!.first { it.isDirectory }.resolve("bin")
        val home = File(System.getProperty("user.home"), ".cargo/bin/cargo" + if (windows) ".exe" else "")
        // Or the app would still contain what an earlier build made.
        files.delete { delete(output) }
        for ((abi, target) in kinds.get()) {
            val clang = bin.resolve("$target${oldest.get()}-clang" + if (windows) ".cmd" else "").path
            val name = target.replace('-', '_')
            exec.exec {
                workingDir = repo.get().asFile
                commandLine(if (home.exists()) home.path else "cargo", "build", "--release", "--package", "fireknock-android", "--target", target)
                environment("CARGO_TARGET_${name.uppercase()}_LINKER", clang)
                environment("CC_$name", clang)
                environment("AR_$name", bin.resolve("llvm-ar" + if (windows) ".exe" else "").path)
                environment("ANDROID_HOME", sdk.get().asFile.path)
                environment("ANDROID_NDK", ndk.get().asFile.path)
                environment("ANDROID_NDK_ROOT", ndk.get().asFile.path)
                // Android 15 and later can use 16 KB memory pages. `defs` fails the build
                // if a function is missing, instead of the app when it starts.
                environment("CARGO_TARGET_${name.uppercase()}_RUSTFLAGS", "-Clink-arg=-Wl,-z,max-page-size=16384,-z,defs")
            }
            files.copy {
                from(repo.file("target/$target/release/libfireknock_android.so"))
                into(output.dir(abi))
            }
        }
    }
}

val rust = tasks.register<RustLibrary>("rustLibrary") {
    kinds.set(chosen)
    oldest.set(oldestAndroid)
    ndk.set(androidComponents.sdkComponents.sdkDirectory.map { it.dir("ndk/$rootNdk") })
    sdk.set(androidComponents.sdkComponents.sdkDirectory)
    repo.set(rootProject.layout.projectDirectory.dir(".."))
}
androidComponents.onVariants { it.sources.jniLibs?.addGeneratedSourceDirectory(rust, RustLibrary::output) }
