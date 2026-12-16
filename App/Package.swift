// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "Giteneitor",
    platforms: [.macOS(.v26)],
    dependencies: [
        .package(path: "../Core"),
    ],
    targets: [
        .executableTarget(
            name: "Giteneitor",
            dependencies: [.product(name: "GiteneitorCore", package: "Core")],
            swiftSettings: [.defaultIsolation(MainActor.self)]
        ),
    ]
)
