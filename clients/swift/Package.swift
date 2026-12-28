// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ServoProtocol",
    platforms: [.macOS(.v14)],
    products: [.library(name: "ServoProtocol", targets: ["ServoProtocol"])],
    targets: [
        .target(name: "ServoProtocol"),
        .testTarget(name: "ServoProtocolTests", dependencies: ["ServoProtocol"]),
    ]
)
