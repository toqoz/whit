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

@MainActor let stories = [
    Story("button", "Button") { ButtonStory() },
    Story("toggle", "Toggle") { ToggleStory() },
    Story("slider", "Slider") { SliderStory() },
]

private struct ButtonStory: View {
    @State private var saves = 0

    var body: some View {
        Button("Save changes") { saves += 1 }
            .buttonStyle(.borderedProminent)
            .caption("Saved \(saves)×")
    }
}

private struct ToggleStory: View {
    @State private var isOn = false

    var body: some View {
        Toggle("Notifications", isOn: $isOn)
            .labelsHidden()
            .caption(isOn ? "Notifications on" : "Notifications off")
    }
}

private struct SliderStory: View {
    @State private var volume = 0.5

    var body: some View {
        Slider(value: $volume)
            .frame(width: 240)
            .caption("Volume \(Int((volume * 100).rounded()))%")
    }
}

private extension View {
    /// Keep the control at the center of the stage and its state above it.
    func caption(_ text: String) -> some View {
        frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .top) {
                Text(text)
                    .font(.footnote)
                    .monospacedDigit()
                    .foregroundStyle(.secondary)
                    .padding(.top, 24)
            }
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
