// swift-tools-version: 6.2
// The speech recogniser of the iOS app: Parakeet v3 through FluidAudio.
//
// A package of its own because FluidAudio must be asked for without its
// default traits, which needs tools 6.2: its text-normalising and
// text-to-speech parts link a prebuilt Rust library that cannot share a
// binary with Lake's own Rust (docs/IOS.md).
import PackageDescription

let package = Package(
    name: "DropletSpeech",
    platforms: [.iOS(.v18), .macOS(.v14)],
    products: [.library(name: "DropletSpeech", targets: ["DropletSpeech"])],
    dependencies: [
        .package(path: "../DropletKit"),
        .package(url: "https://github.com/FluidInference/FluidAudio.git", exact: "0.18.8", traits: []),
    ],
    targets: [
        .target(
            name: "DropletSpeech",
            dependencies: [
                .product(name: "LakeBridge", package: "DropletKit"),
                .product(name: "FluidAudio", package: "FluidAudio"),
            ],
            swiftSettings: [.swiftLanguageMode(.v5)]
        )
    ]
)
