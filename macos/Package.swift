// swift-tools-version: 6.2
import PackageDescription

// The Rust services are linked in as a static library (crates/ffi). Build it first with
// scripts/build-rust.sh (build-app.sh does that for you); it lands in build/rust.
let rustLibraryDirectory = Context.packageDirectory + "/build/rust"

let package = Package(
    name: "Varve",
    defaultLocalization: "en",
    platforms: [.macOS(.v26)],
    products: [
        .executable(name: "Varve", targets: ["Varve"]),
        .library(name: "VarveKit", targets: ["VarveKit"]),
    ],
    targets: [
        // The C interface of crates/ffi.
        .systemLibrary(name: "CVarve", path: "Sources/CVarve"),
        // Swift access to the services: typed async calls, cancelling, events. No UI.
        .target(
            name: "VarveKit",
            dependencies: ["CVarve"],
            linkerSettings: [.unsafeFlags(["-L", rustLibraryDirectory])]
        ),
        .executableTarget(
            name: "Varve",
            dependencies: ["VarveKit"],
            swiftSettings: [.defaultIsolation(MainActor.self)]
        ),
        .testTarget(
            name: "VarveKitTests",
            dependencies: ["VarveKit"],
            resources: [.copy("Fixtures")]
        ),
    ]
)
