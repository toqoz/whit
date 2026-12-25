#if DEBUG && (os(iOS) || os(macOS))
import SwiftUI
#if os(iOS)
import UIKit
#else
import AppKit
#endif

public extension View {
    /// Attach to a scene root, and to any sheet where reports should be visible.
    @MainActor
    func whitLogBox(_ box: WhitLogBox) -> some View {
        overlay(alignment: .bottom) { Banner(box: box) }
    }
}

private extension Entry.Kind {
    var icon: String { self == .warning ? "exclamationmark.triangle.fill" : "exclamationmark.octagon.fill" }
    var tint: Color { self == .warning ? .yellow : .red }
}

@MainActor
private struct Banner: View {
    let box: WhitLogBox
    @State private var showingReports = false

    var body: some View {
        if let latest = box.banner {
            HStack(spacing: 0) {
                Button {
                    showingReports = true
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: latest.kind.icon)
                            .foregroundStyle(latest.kind.tint)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Whit LogBox · \(latest.kind.rawValue) · \(box.entries.count)")
                                .font(.caption.weight(.semibold))
                            Text(verbatim: latest.message)
                                .lineLimit(2)
                                .font(.subheadline)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(12)
                    .contentShape(Rectangle())
                }
                .accessibilityHint("Opens reports and backtraces")
                Button {
                    box.hide()
                } label: {
                    Image(systemName: "xmark")
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Hide log banner")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.white)
            .frame(maxWidth: 560)
            .background(Color(white: 0.12), in: RoundedRectangle(cornerRadius: 14))
            .shadow(color: .black.opacity(0.18), radius: 8, y: 3)
            .padding()
            .sheet(isPresented: $showingReports) { Reports(box: box) }
        }
    }
}

@MainActor
private struct Reports: View {
    let box: WhitLogBox
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                ForEach(box.entries.reversed()) { entry in
                    ReportSection(entry: entry)
                }
            }
            .navigationTitle("Whit LogBox")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Clear all", role: .destructive) {
                        dismiss()
                        box.clear()
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        #if os(macOS)
        // A Mac sheet takes the size of its content, and a list has none.
        .frame(minWidth: 560, minHeight: 420)
        #endif
    }
}

@MainActor
private struct ReportSection: View {
    let entry: Entry
    @State private var copiedFrames: Int?
    @State private var showEarlier = false

    var body: some View {
        Section {
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: entry.message).font(.body.weight(.medium))
                if let location = entry.location {
                    Text(verbatim: location)
                        .font(.callout.monospaced())
                        .foregroundStyle(.secondary)
                }
            }
            .textSelection(.enabled)
            if !entry.frames.isEmpty {
                DisclosureGroup("Rust backtrace (\(entry.frames.count))") {
                    let earlier = entry.leadingFrameCount
                    if earlier > 0 {
                        Button(showEarlier ? "Hide earlier frames (\(earlier))" : "Show earlier frames (\(earlier))") {
                            showEarlier.toggle()
                        }
                        .buttonStyle(.borderless)
                    }
                    ForEach((showEarlier ? 0 : earlier)..<entry.frames.count, id: \.self) { index in
                        Text(verbatim: entry.displayFrame(at: index))
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    }
                }
            }
            Button {
                copy(entry.report)
                copiedFrames = entry.frames.count
            } label: {
                if copiedFrames == entry.frames.count {
                    Label("Copied", systemImage: "checkmark")
                } else {
                    Label("Copy report", systemImage: "doc.on.doc")
                }
            }
        } header: {
            Label {
                Text(entry.kind.rawValue)
            } icon: {
                Image(systemName: entry.kind.icon).foregroundStyle(entry.kind.tint)
            }
        }
    }

    private func copy(_ report: String) {
        #if os(iOS)
        // Keep the explicit copy local and expire it after five minutes.
        UIPasteboard.general.setItems([["public.utf8-plain-text": report]], options: [
            .localOnly: true, .expirationDate: Date().addingTimeInterval(300)
        ])
        #else
        // Keep the copy off Universal Clipboard. A Mac pasteboard cannot expire.
        NSPasteboard.general.prepareForNewContents(with: .currentHostOnly)
        NSPasteboard.general.setString(report, forType: .string)
        #endif
    }
}
#endif
