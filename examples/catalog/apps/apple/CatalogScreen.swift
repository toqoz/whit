import Foundation
import SwiftUI
import WhitQuery
import WhitRestore

#if DEBUG
import WhitLogBox
#endif

/// The screen that the launch arguments ask for, in both apps.
struct CatalogScreen: View {
    var body: some View {
        if ProcessInfo.processInfo.arguments.contains("-fields") {
            FieldsDemo()
        } else if ProcessInfo.processInfo.arguments.contains("-canvas") {
            CanvasDemo()
        } else {
            RestorationHost(initial: CatalogNavigation()) { session in
                DirectoryEntry().visitScope(session.navigation.directory, in: session)
            }
        }
    }
}

private struct CatalogNavigation: Codable, Equatable, Sendable {
    var directory = VisitID()
}

@MainActor
private struct DirectoryEntry: View {
    @RestorableState("search") private var text = ""
    @RestorableState("directory-position") private var position: DirectoryPosition? = nil

    var body: some View {
        DirectoryScreen(text: $text, checkpoint: $position)
    }
}

// Only cache public sample rows here. Search and cursor live in the separate visit checkpoint.
private enum LaunchRows {
    static let file = URL.cachesDirectory.appending(path: "demo-directory-v1.json")
    static func restore() async -> [ProductRow]? {
        guard let bytes = try? Data(contentsOf: file), bytes.count < 4096,
              let ids = try? JSONDecoder().decode([UInt32].self, from: bytes),
              ids.first == 100500, ids.count <= 40, Set(ids).count == ids.count else { return nil }
        return ids.map { ProductRow(id: $0, name: "Product \($0)") }
    }
    static func save(_ rows: [ProductRow]) async {
        guard let start = rows.firstIndex(where: { $0.id == 100500 }) else { return }
        let ids = rows[start...].prefix(40).map(\.id)
        try? JSONEncoder().encode(ids).write(to: file, options: .atomic)
    }
}

@MainActor @Observable
private final class Launch {
    var session: CatalogSession?
    var manual: ManualDirectory?
    var details: DetailQueries?
    var prepend: PrependAction?

    func connect(_ key: String) async throws -> DirectoryModel {
        let session = await Task.detached(priority: .userInitiated) { CatalogSession.demo() }.value
        try Task.checkCancellation()
        self.session = session
        details = DetailQueries(session.details())
        prepend = PrependAction(session.prepend())
        if ProcessInfo.processInfo.arguments.contains("-manual") {
            let slow = ProcessInfo.processInfo.arguments.contains("-slowReads")
            let source = ManualDirectory(session, delay: slow ? .seconds(5) : .zero)
            manual = source
            return source.observed()
        }
        return DirectoryQueries(session.directory()).observed(key, anchor: 100500, debounceMs: 0)
    }
}

/// Tells a UI test when the list is at rest: the scroll has ended, no rows are
/// being read and the content has not moved for a tenth of a second. The number
/// grows each time the list leaves that state, so that a test does not take the
/// rest before its gesture for the one after it.
@MainActor @Observable
private final class ListRest {
    private(set) var label = "busy 0"
    @ObservationIgnored private var count = 0
    @ObservationIgnored private var resting = false
    @ObservationIgnored private var wait: Task<Void, Never>?
    @ObservationIgnored var scrolling = false { didSet { changed() } }
    // Asked when the list could come to rest, as SwiftUI passes on a change late.
    @ObservationIgnored var isReading: () -> Bool = { true }

    func changed() {
        wait?.cancel()
        wait = nil
        if resting {
            resting = false
            count += 1
            label = "busy \(count)"
        }
        guard !scrolling else { return }
        wait = Task { [weak self] in
            while true {
                try? await Task.sleep(for: .milliseconds(100))
                // The list can also have moved after the sleep ended.
                guard !Task.isCancelled, let self else { return }
                if isReading() { continue }
                resting = true
                label = "resting \(count)"
                return
            }
        }
    }
}

// A view of its own, so that the list is not drawn again for it.
@MainActor
private struct ListRestLabel: View {
    let rest: ListRest
    let model: DirectoryModel
    let launch: Launch

    var body: some View {
        Text(rest.label)
            .font(.system(size: 6))
            .accessibilityIdentifier("list-rest")
            .accessibilityValue("revision \(model.revision ?? 0)")
            .allowsHitTesting(false)
            .onChange(of: model.revision) { rest.changed() }
            .onChange(of: model.isFetching) { rest.changed() }
            .onAppear {
                // Not this view, which would keep rest in memory through itself.
                rest.isReading = { [model, launch] in
                    if let manual = launch.manual, manual.isReading || manual.revision != model.revision { return true }
                    return model.revision == nil || model.isFetching || model.isPlaceholderData || model.isPreviousData
                }
                rest.changed()
            }
    }
}

@MainActor
private struct DirectoryScreen: View {
    @State private var rest = ProcessInfo.processInfo.arguments.contains("-listRest") ? ListRest() : nil
    // Rows of two heights, to check a list whose rows above differ.
    private let tall = ProcessInfo.processInfo.arguments.contains("-tall")
    @State private var model: DirectoryModel
    @State private var launch: Launch
    @Binding private var text: String
    @Binding private var checkpoint: DirectoryPosition?
    @State private var selected: ProductRow?

    init(text: Binding<String>, checkpoint: Binding<DirectoryPosition?>) {
        let launch = Launch()
        let initial = text.wrappedValue
        _text = text
        _checkpoint = checkpoint
        _launch = State(initialValue: launch)
        _model = State(initialValue: DirectoryModel(key: initial, restore: {
            initial.isEmpty ? await LaunchRows.restore() : nil
        }) { key in
            try await launch.connect(key)
        })
    }

    var body: some View {
        NavigationStack {
            InfiniteQueryList(model, id: \.id, restoring: $checkpoint) { row in
                Button {
                    guard let details = launch.details, !model.isPlaceholderData else { return }
                    details.prefetch(row.id)
                    selected = row
                } label: {
                    HStack {
                        Text(row.name)
                        Spacer()
                        Text(String(row.id)).foregroundStyle(.secondary)
                    }
                    .frame(minHeight: tall && row.id % 3 == 0 ? 120 : 48)
                    .contentShape(Rectangle())
                    .padding(.horizontal)
                }
                .buttonStyle(.plain)
            }
            .onScrollPhaseChange { _, phase in rest?.scrolling = phase != .idle }
            .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { _, _ in rest?.changed() }
            .overlay(alignment: .bottom) { if let rest { ListRestLabel(rest: rest, model: model, launch: launch) } }
            .navigationTitle("Catalog")
            .searchable(text: $text)
            .task(id: text) {
                do { try await Task.sleep(for: .milliseconds(80)) } catch { return }
                model.key = text
            }
            .task(id: model.revision) {
                if model.key.isEmpty, !model.isPreviousData, model.revision != nil, let rows = model.data {
                    await LaunchRows.save(rows)
                }
            }
            .toolbar {
                if let prepend = launch.prepend {
                    Button("Sync +10") {
                        Task {
                            try await prepend(10)
                            launch.manual?.refresh()
                            // The new rows are outside the window, so the list may not change.
                            rest?.changed()
                        }
                    }
                    .disabled(prepend.isRunning)
                }
            }
            .sheet(isPresented: Binding(get: { selected != nil }, set: { if !$0 { selected = nil } }), onDismiss: { launch.manual?.refresh() }) {
                if let row = selected, let details = launch.details, let session = launch.session {
                    Editor(row: row, details: details, command: session.rename())
                        #if DEBUG
                        .whitLogBox(CatalogLog.box)
                        #endif
                }
            }
        }
    }
}

@MainActor
private struct Editor: View {
    @Environment(\.dismiss) private var dismiss
    @State private var detail: DetailModel
    @State private var rename: RenameProductAction
    @State private var name: String

    init(row: ProductRow, details: DetailQueries, command: RenameProductCommand) {
        _detail = State(initialValue: details.observed(row.id, placeholder: row.name))
        _rename = State(initialValue: RenameProductAction(command))
        _name = State(initialValue: row.name)
    }

    var body: some View {
        Form {
            Text(detail.data ?? "")
            TextField("Name", text: $name)
            if rename.error != nil { Text("Enter a unique, nonempty name.") }
            Button("Save") {
                Task {
                    do {
                        try await rename(Rename(id: detail.key, name: name))
                        dismiss()
                    } catch { return }
                }
            }.disabled(rename.isRunning)
            #if os(macOS)
            // A Mac sheet has no swipe to dismiss it.
            Button("Cancel", role: .cancel) { dismiss() }
                .keyboardShortcut(.cancelAction)
            #endif
        }
        #if os(macOS)
        .formStyle(.grouped)
        .frame(width: 360)
        #endif
        .task { await detail.run() }
    }
}
