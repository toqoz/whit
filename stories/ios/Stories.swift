import SwiftUI

// Shown if there is no stories.toml.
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
