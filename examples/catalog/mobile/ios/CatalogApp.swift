import Foundation
import SwiftUI
import WhitQuery
import WhitRestore

#if DEBUG
import WhitLogBox
#endif

#if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
import Darwin

// Only the reporter worker updates this mapping. The test reads it after
// process exit, or after the caught control has published its stack.
private final class ProbeMeter: @unchecked Sendable {
    private static let words = 5 + 129
    private static let size = words * MemoryLayout<UInt32>.stride
    private let counts: UnsafeMutablePointer<UInt32>

    init?() {
        guard let token = ProcessInfo.processInfo.environment["WHIT_CATALOG_CI_METER"],
              UUID(uuidString: token) != nil else { return nil }
        let pid = getpid()
        let path = NSHomeDirectory() + "/tmp/\(token)-\(pid)"
        // simctl can return just a PID when a short-lived process exits.
        // Capture the Rust probe and Swift terminal diagnostic in the app.
        if ProcessInfo.processInfo.environment["WHIT_CATALOG_CI_FATAL"] == "1" {
            let log = open(path + ".stderr", O_CREAT | O_EXCL | O_WRONLY, 0o600)
            guard log >= 0 else { return nil }
            defer { if log != STDERR_FILENO { close(log) } }
            guard dup2(log, STDERR_FILENO) >= 0 else { return nil }
        }
        let fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0o600)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        guard ftruncate(fd, off_t(Self.size)) == 0,
              let mapping = mmap(nil, Self.size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0),
              mapping != MAP_FAILED else { return nil }
        counts = mapping.bindMemory(to: UInt32.self, capacity: Self.words)
        counts.initialize(repeating: 0, count: Self.words)
        counts[0] = UInt32(pid) // Setup sentinel even when no line reaches the sink.
    }

    deinit { munmap(counts, Self.size) }

    func setup(_ duration: UInt64) {
        counts[4] = UInt32(clamping: duration)
    }

    func completed(_ line: String, writeNS: UInt64) {
        let index = Int(counts[3])
        if index < 129 {
            counts[5 + index] = UInt32(clamping: writeNS)
            counts[3] &+= 1
        }
        if line.hasPrefix("rust.panic file=") {
            counts[1] &+= 1
        } else if line.utf8.drop(while: { $0 != UInt8(ascii: "[") }).starts(with: "[whit:v2 component ".utf8) {
            counts[2] &+= 1
        }
    }
}
#endif

private final class CatalogPanicLog: WhitLogSink, Sendable {
    private let system = WhitSystemLog(subsystem: "dev.whit.catalog")
    #if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
    private let meter = ProbeMeter()

    init() {
        if ProcessInfo.processInfo.environment["WHIT_WARM"] == "1" {
            let start = DispatchTime.now().uptimeNanoseconds
            // A synthetic location exercises the same public error path,
            // but cannot match the probe in diagnostics.rs or its meter.
            system.writePanicLine("rust.panic file=warmup.rs line=1 column=1")
            meter?.setup(DispatchTime.now().uptimeNanoseconds &- start)
        }
    }
    #endif
    #if DEBUG
    private let box: WhitLogBox?

    init(_ box: WhitLogBox?) { self.box = box }
    #endif

    func writeLine(line: String) {
        #if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
        let start = DispatchTime.now().uptimeNanoseconds
        #endif
        system.writePanicLine(line)
        #if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
        meter?.completed(line, writeNS: DispatchTime.now().uptimeNanoseconds &- start)
        #endif
        #if DEBUG
        box?.report(line)
        #endif
    }
}

@main @MainActor
struct CatalogApp: App {
    #if DEBUG
    fileprivate static let logBox = WhitLogBox()
    #endif

    init() {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        let box = args.contains("-whit-logbox-off") ? nil : Self.logBox
        if !installCatalogPanicReports(sink: CatalogPanicLog(box)) {
            box?.warning("Could not start the Catalog panic reporter")
        } else if args.contains("-whit-logbox-demo") {
            demoCatalogPanic()
        }
        #else
        _ = installCatalogPanicReports(sink: CatalogPanicLog())
        #endif
    }

    var body: some Scene {
        WindowGroup {
            RestorationHost(initial: CatalogNavigation()) { session in
                DirectoryEntry().visitScope(session.navigation.directory, in: session)
            }
            #if DEBUG
            .whitLogBox(Self.logBox)
            #endif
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
            let source = ManualDirectory(session)
            manual = source
            return source.observed()
        }
        return DirectoryQueries(session.directory()).observed(key, anchor: 100500, debounceMs: 0)
    }
}

@MainActor
private struct DirectoryScreen: View {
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
                    .frame(minHeight: 48)
                    .contentShape(Rectangle())
                    .padding(.horizontal)
                }
                .buttonStyle(.plain)
            }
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
                    Button("Sync +10") { Task { try await prepend(10); launch.manual?.refresh() } }
                        .disabled(prepend.isRunning)
                }
            }
            .sheet(isPresented: Binding(get: { selected != nil }, set: { if !$0 { selected = nil } }), onDismiss: { launch.manual?.refresh() }) {
                if let row = selected, let details = launch.details, let session = launch.session {
                    Editor(row: row, details: details, command: session.rename())
                        #if DEBUG
                        .whitLogBox(CatalogApp.logBox)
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
        }
        .task { await detail.run() }
    }
}
