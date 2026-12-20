// Reached without a module name: Swift
/// An opt-in checkpoint for a seekable query. The versioned cursor and filter
/// token is made and validated by Rust; the offset is in native SwiftUI points.
public struct QueryPosition: Swift.Codable, Swift.Sendable, Swift.Equatable {
    public let token: Swift.String
    public let offset: Swift.Double
    public let layout: Swift.String

    public init(token: Swift.String, offset: Swift.Double, layout: Swift.String) {
        self.token = token
        self.offset = offset
        self.layout = layout
    }

    public func offset(in layout: Swift.String, exact: Swift.Bool) -> Swift.Double {
        exact && self.layout == layout && offset.isFinite ? max(0, offset) : 0
    }
}
