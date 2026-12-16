// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "GiteneitorCore",
    defaultLocalization: "en",
    platforms: [.macOS(.v26)],
    products: [
        .library(name: "GiteneitorCore", targets: ["GiteneitorCore"]),
    ],
    targets: [
        .target(name: "GiteneitorCore", resources: [.process("Resources")]),
        .testTarget(name: "GiteneitorCoreTests", dependencies: ["GiteneitorCore"]),
    ]
)
