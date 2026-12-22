// swift-tools-version: 5.8
// DropletKit: everything in the iOS app that needs no Apple framework, so it
// builds and is tested on any machine with Swift (docs/IOS.md).
import PackageDescription

let package = Package(
    name: "DropletKit",
    platforms: [.iOS("17.0"), .macOS("13.0")],
    products: [
        .library(name: "DropletKit", targets: ["DropletKit"]),
        .library(name: "LakeBridge", targets: ["LakeBridge"]),
        .library(name: "DropletKitChecks", targets: ["DropletKitChecks"]),
        .executable(name: "droplet-kit-check", targets: ["droplet-kit-check"]),
    ],
    targets: [
        // The C header of crates/lake-ffi. The library itself (liblake_ffi.a,
        // built by cargo) is found through the linker's search path.
        .systemLibrary(name: "CLakeFFI"),
        // The Bluetooth protocol (droplet-device docs/BLE.md), pulling clips
        // with resume, a simulated Droplet, timings.
        .target(name: "DropletKit"),
        // Lake's core from Swift, and what happens to a clip once it arrives.
        .target(
            name: "LakeBridge", dependencies: ["CLakeFFI", "DropletKit"],
            linkerSettings: [
                // what the Rust library needs of the system
                .linkedLibrary("asound", .when(platforms: [.linux])),
                .linkedLibrary("m", .when(platforms: [.linux])),
                .linkedFramework("AVFAudio", .when(platforms: [.iOS])),
                .linkedFramework("AudioToolbox", .when(platforms: [.iOS, .macOS])),
                .linkedFramework("CoreAudio", .when(platforms: [.iOS, .macOS])),
                .linkedFramework("Security", .when(platforms: [.iOS, .macOS])),
            ]
        ),
        // The checks, as plain functions: XCTest runs them, and so does the
        // command below where XCTest is not to be had.
        .target(name: "DropletKitChecks", dependencies: ["DropletKit", "LakeBridge"]),
        .executableTarget(name: "droplet-kit-check", dependencies: ["DropletKitChecks"]),
        .testTarget(name: "DropletKitTests", dependencies: ["DropletKitChecks"]),
    ]
)
