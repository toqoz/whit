// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "WhitQuery",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "WhitQuery", targets: ["WhitQuery"]),
        .library(name: "WhitRestore", targets: ["WhitRestore"]),
        .library(name: "WhitLogBox", targets: ["WhitLogBox"]),
    ],
    targets: [
        .target(name: "WhitQuery", path: "query/swift"),
        .target(name: "WhitRestore", path: "restore/swift", exclude: ["README.md"]),
        .target(name: "WhitLogBox", path: "tracing/swift", exclude: ["README.md"]),
        .testTarget(name: "WhitLogBoxTests", dependencies: ["WhitLogBox"], path: "tracing/tests-swift"),
        .testTarget(name: "WhitRestoreTests", dependencies: ["WhitRestore"], path: "restore/tests"),
    ]
)
