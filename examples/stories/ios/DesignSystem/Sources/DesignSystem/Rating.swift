import SwiftUI

/// One to five stars. Tap a star to choose it.
public struct Rating: View {
    @Binding private var value: Int

    public init(value: Binding<Int>) {
        _value = value
    }

    public var body: some View {
        HStack(spacing: 8) {
            ForEach(1...5, id: \.self) { star in
                Button { value = star } label: {
                    Image(systemName: star <= value ? "star.fill" : "star")
                        .font(.system(size: 28))
                        .frame(width: 44, height: 44)
                }
                .buttonStyle(.plain)
            }
        }
        .foregroundStyle(Color("Brand", bundle: .module))
    }
}
