import SwiftUI

/// Around every story. This is the place for your theme.
struct Stage<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View { content.padding(16) }
}
