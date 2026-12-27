import SwiftUI

/// A count on the brand color. It is internal to the package, which the
/// stories reach as tests do.
struct Badge: View {
    private let count: Int

    init(count: Int) {
        self.count = count
    }

    var body: some View {
        Text("\(count)")
            .font(.system(size: 20, weight: .semibold))
            .foregroundStyle(.white)
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .background(Color("Brand", bundle: .module), in: .capsule)
    }
}
