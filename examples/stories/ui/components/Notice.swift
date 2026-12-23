import SwiftUI

public enum Tone {
    case info, danger
}

/// A message that the user can close.
public struct Notice: View {
    private let text: String
    private let tone: Tone
    private let onClose: () -> Void

    public init(text: String, tone: Tone = .info, onClose: @escaping () -> Void) {
        self.text = text
        self.tone = tone
        self.onClose = onClose
    }

    public var body: some View {
        HStack(spacing: 12) {
            Text(text)
                .font(.system(size: 16))
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Close", systemImage: "xmark", action: onClose)
                .labelStyle(.iconOnly)
        }
        .foregroundStyle(.white)
        .padding(16)
        .background(tone == .danger ? Color.red : Color("Brand", bundle: .module), in: .rect(cornerRadius: 12))
    }
}
