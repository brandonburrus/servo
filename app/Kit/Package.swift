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

// What is drawn needs AppKit. The rest is also tested on Linux.
#if os(macOS)
    package.products.append(.library(name: "ServoUI", targets: ["ServoUI"]))
    package.targets += [
        .target(
            name: "ServoUI", dependencies: ["ServoKit"],
            resources: [.copy("Highlight"), .copy("Icons"), .copy("Logos"), .copy("Fonts")],
            swiftSettings: [.defaultIsolation(MainActor.self)]),
        .testTarget(name: "ServoUITests", dependencies: ["ServoUI"]),
    ]
#endif
