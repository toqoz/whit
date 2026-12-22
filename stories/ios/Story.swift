import SwiftUI
import UIKit

/// A component the viewer can show by name. Give the counterpart on Android
/// the same ID to see the two side by side.
struct Story {
    let id: String
    let title: String
    let content: @MainActor () -> AnyView

    init<Content: View>(_ id: String, _ title: String,
                        @ViewBuilder content: @escaping @MainActor () -> Content) {
        self.id = id
        self.title = title
        self.content = { AnyView(content()) }
    }
}

/// The UIKit fixture finds this class by name, so it needs no generated header.
@objc(WhitStories) @MainActor
final class StoryRegistry: NSObject {
    @objc(manifest) static func manifest() -> [[String: String]] {
        stories.map { ["id": $0.id, "title": $0.title, "framework": "SwiftUI"] }
    }

    @objc(controllerForStory:) static func controller(for id: String) -> UIViewController? {
        guard let story = stories.first(where: { $0.id == id }) else { return nil }
        let host = UIHostingController(rootView: story.content())
        // The stage is a crop in the middle of the screen, not a full window.
        host.safeAreaRegions = []
        host.view.backgroundColor = .systemBackground
        return host
    }
}
