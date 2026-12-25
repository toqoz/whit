import Foundation
import WhitQuery

#if DEBUG
import WhitLogBox
#endif

#if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
import Darwin

// Only the reporter worker updates this mapping. The test reads it after
// process exit, or after the caught control has published its stack.
private final class ProbeMeter: @unchecked Sendable {
    private static let size = 3 * MemoryLayout<UInt32>.stride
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
            // The exit is deliberate. Without a crash port, macOS writes no
            // report and shows no "quit unexpectedly" window on a developer's
            // Mac. The trap still ends the process the same way.
            let crashes = exception_mask_t((1 << EXC_CRASH) | (1 << EXC_CORPSE_NOTIFY))
            _ = task_set_exception_ports(
                mach_task_self_, crashes, mach_port_t(MACH_PORT_NULL), EXCEPTION_DEFAULT, THREAD_STATE_NONE)
        }
        let fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0o600)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        guard ftruncate(fd, off_t(Self.size)) == 0,
              let mapping = mmap(nil, Self.size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0),
              mapping != MAP_FAILED else { return nil }
        counts = mapping.bindMemory(to: UInt32.self, capacity: 3)
        counts.initialize(repeating: 0, count: 3)
        counts[0] = UInt32(pid) // Setup sentinel even when no line reaches the sink.
    }

    deinit { munmap(counts, Self.size) }

    func completed(_ line: String) {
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
    #endif
    #if DEBUG
    private let box: WhitLogBox?

    init(_ box: WhitLogBox?) { self.box = box }
    #endif

    func writeLine(line: String) {
        system.writePanicLine(line)
        #if WHIT_CATALOG_CI_PANIC && targetEnvironment(simulator) && !DEBUG
        meter?.completed(line)
        #endif
        #if DEBUG
        box?.report(line)
        #endif
    }
}

/// The panic reporter of the process and the LogBox that Debug builds show.
@MainActor
enum CatalogLog {
    #if DEBUG
    static let box = WhitLogBox()
    #endif

    /// Call once, when the app starts.
    static func install() {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        let box = args.contains("-whit-logbox-off") ? nil : Self.box
        if !installCatalogPanicReports(sink: CatalogPanicLog(box)) {
            box?.warning("Could not start the Catalog panic reporter")
        } else if args.contains("-whit-logbox-demo") {
            demoCatalogPanic()
        }
        #else
        _ = installCatalogPanicReports(sink: CatalogPanicLog())
        #endif
    }
}
