// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "ServoKit",
    platforms: [.macOS(.v26)],
    products: [.library(name: "ServoKit", targets: ["ServoKit"])],
    dependencies: [
        .package(path: "../../clients/swift"),
        .package(url: "https://github.com/swiftlang/swift-markdown.git", from: "0.8.0"),
    ],
    targets: [
        .target(
            name: "ServoKit",
            dependencies: [
                .product(name: "ServoProtocol", package: "swift"),
                .product(name: "Markdown", package: "swift-markdown"),
            ]),
        .testTarget(name: "ServoKitTests", dependencies: ["ServoKit"]),
    ]
)
