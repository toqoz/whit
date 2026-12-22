import DesignSystem
import SwiftUI

@MainActor let stories = [
    Story("rating", "Rating") { RatingStory() },
    Story("badge", "Badge") { Badge(count: 12) },
]

private struct RatingStory: View {
    @State private var value = 3

    var body: some View { Rating(value: $value) }
}
