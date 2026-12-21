#if canImport(OSLog)
import Foundation

func checkPanicLog() {
    let uuid = "00112233445566778899aabbccddeeff"
    let frame = "rust.backtrace 0: [whit:v2 component macho \(uuid) aarch64 0x100000bad]"
    let external = "rust.backtrace 127: [whit:v2 external macho \(uuid) x86_64 0xffffffffffffffff]"
    let details = "private_symbol at /home/name/main.rs:9] \(external)"
    let parsed = WhitSystemLog.panicFrame(frame + " " + details)
    precondition(parsed?.marker == frame && parsed?.details == details)
    precondition(WhitSystemLog.panicFrame(external)?.marker == external)
    precondition(WhitSystemLog.panicFrame(external)?.details == "")

    let invalid: [String] = [
        "rust.panic message=" + frame,
        "trace\n" + frame,
        "rust.backtrace 1: [whit:v2 secret]",
        "rust.backtrace 1: [whit:v2 component <unavailable>]",
        frame + "secret",
        frame + " " + String(repeating: "x", count: 1024),
        String(frame.dropLast()),
        frame.replacingOccurrences(of: "0:", with: "128:"),
        frame.replacingOccurrences(of: "0:", with: "１２:"),
        frame.replacingOccurrences(of: "component", with: "secret"),
        frame.replacingOccurrences(of: "macho", with: "elf"),
        frame.replacingOccurrences(of: uuid, with: String(repeating: "0", count: 32)),
        frame.replacingOccurrences(of: uuid, with: String(uuid.dropLast())),
        frame.replacingOccurrences(of: uuid, with: String(repeating: "z", count: 32)),
        frame.replacingOccurrences(of: "aarch64", with: "secret"),
        frame.replacingOccurrences(of: "0x100000bad", with: "0xsecret"),
        frame.replacingOccurrences(of: "0x100000bad", with: "0x10000000000000000"),
        frame.replacingOccurrences(of: "0x100000bad", with: "0x"),
    ]
    for malformed in invalid {
        precondition(WhitSystemLog.panicFrame(malformed) == nil)
    }
}
#endif
