// swift-tools-version: 6.0.0

// Written by tools/release.sh for the release 0.1.0 from ios/sdk/Package.swift, where a change to it belongs.
// Swift Package Manager reads the manifest at the root of the tag it resolves, so it stands in the commit the tag
// names and in no other: the package is under ios/sdk, and main holds nothing of a platform at its root.

import PackageDescription

let package = Package(
    name: "CraftBridge",
    platforms: [.iOS("17.0")],
    products: [
        .library(name: "CraftBridge", targets: ["CraftBridge"]),
        .library(name: "CraftBridgeEffects", targets: ["CraftBridgeEffects"]),
    ],
    targets: [
        .binaryTarget(
            name: "CraftBridgeFFIBinary",
            url: "https://github.com/ChristopherLinnett/craftbridge/releases/download/0.1.0/CraftBridgeFFIBinary-0.1.0.xcframework.zip",
            checksum: "f653b443df2ebc04a0868ac42c2c6a1acb6941345abb11762cdeb604995cce9e"),
        .target(
            name: "CraftBridgeFFI",
            dependencies: ["CraftBridgeFFIBinary"],
            path: "ios/sdk/Sources/CraftBridgeFFI"),
        .target(
            name: "CraftBridge",
            dependencies: ["CraftBridgeFFI"],
            path: "ios/sdk/Sources/CraftBridge"),
        .target(
            name: "CraftBridgeEffects",
            dependencies: ["CraftBridge", "CraftBridgeFFI"],
            path: "ios/sdk/Sources/CraftBridgeEffects"),
    ],
    swiftLanguageModes: [.v6]
)
