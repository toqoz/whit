use super::bounded;
use std::fmt::Write;

const FRAMES: usize = 128;

/// Only walk the stack here. Keep the unwind callback allocation-free and
/// independent of the loader, symbol reader and application sink.
pub(super) fn capture() -> Vec<usize> {
    let mut ips = Vec::with_capacity(FRAMES);
    backtrace::trace(|frame| {
        let ip = frame.ip() as usize;
        if ip != 0 {
            ips.push(ip);
        }
        ips.len() < FRAMES
    });
    ips
}

pub(super) fn deliver(ips: &[usize], sink: &mut impl FnMut(String) -> bool) -> bool {
    if ips.is_empty() {
        return sink("rust.backtrace 0: <unavailable>".into());
    }
    let mut lines: Vec<_> = (0..ips.len())
        .map(|n| format!("rust.backtrace {n}: "))
        .collect();
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    images::annotate(ips, &mut lines);

    for (&ip, mut line) in ips.iter().zip(lines) {
        let prefix = line.len();
        // resolve adjusts the return address internally. Keep inlined
        // functions together so every physical frame takes one log line.
        backtrace::resolve(ip as *mut _, |symbol| {
            if line.len() >= 1024 {
                return;
            }
            if line.len() > prefix {
                line.push_str(" <- ");
            }
            if let Some(name) = symbol.name() {
                let _ = write!(line, "{name:#}");
            } else {
                line.push_str("<unknown>");
            }
            if let Some(file) = symbol.filename().and_then(|path| path.file_name()) {
                let _ = write!(line, " at {}", file.to_string_lossy());
                if let Some(n) = symbol.lineno() {
                    let _ = write!(line, ":{n}");
                }
            }
        });
        if line.len() == prefix {
            line.push_str("<unknown>");
        }
        if !sink(bounded(&line, 1024).replace(char::is_control, " ")) {
            return false;
        }
    }
    true
}

#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios"
))]
mod images {
    use findshlibs::{Segment, SharedLibrary, SharedLibraryId, TargetSharedLibrary};
    use std::cell::LazyCell;
    use std::env::consts::ARCH;
    use std::fmt::Write;

    fn identity(id: SharedLibraryId) -> Option<String> {
        let format = match id {
            SharedLibraryId::GnuBuildId(_) => "elf",
            SharedLibraryId::Uuid(_) => "macho",
            _ => return None,
        };
        let bytes = id.as_bytes();
        if bytes.len() > 64 || bytes.iter().all(|&b| b == 0) {
            return None;
        }
        Some(format!(
            "{format} {} {ARCH}",
            id.to_string().replace('-', "")
        ))
    }

    // Match backtrace::resolve's IP adjustment. Subtract the signed slide,
    // retaining Mach-O's preferred __TEXT vmaddr even for negative slides.
    fn call_site(ip: usize, slide: usize, start: usize, len: usize) -> Option<usize> {
        let pc = ip.checked_sub(1)?.wrapping_sub(slide);
        (pc.wrapping_sub(start) < len).then_some(pc)
    }

    /// Read IDs from loaded images, including libraries mapped directly
    /// from an APK. Never look up an image by name or log a load address.
    pub(super) fn annotate(ips: &[usize], lines: &mut [String]) {
        if !matches!(ARCH, "aarch64" | "arm" | "x86" | "x86_64") {
            return;
        }
        TargetSharedLibrary::each(|image| {
            let id = LazyCell::new(|| image.id().and_then(identity));
            let slide = image.virtual_memory_bias().0;
            for segment in image.segments().filter(Segment::is_code) {
                let start = segment.stated_virtual_memory_address().0;
                for (&ip, line) in ips.iter().zip(&mut *lines) {
                    if let Some(pc) = call_site(ip, slide, start, segment.len())
                        && let Some(id) = id.as_ref()
                    {
                        let _ = write!(line, "[whit:v1 {id} {pc:#x}] ");
                    }
                }
            }
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn addresses_are_unslid_and_point_inside_the_call() {
            // Same segment at two different runtime addresses. The return
            // address can be exactly one byte beyond the executable range.
            assert_eq!(call_site(0x9400, 0x4000, 0x5000, 0x400), Some(0x53ff));
            assert_eq!(
                call_site(0x3400, (-0x2000isize) as usize, 0x5000, 0x400),
                Some(0x53ff)
            );
            assert_eq!(call_site(0x9000, 0x4000, 0x5000, 0x400), None);
            assert_eq!(call_site(0x9401, 0x4000, 0x5000, 0x400), None);
            assert_eq!(call_site(0, 0, 0, usize::MAX), None);
        }

        #[test]
        fn identifiers_preserve_full_byte_order_and_distinguish_formats() {
            let mut bytes = [0; 16];
            bytes[1] = 0xab;
            bytes[15] = 0xff;
            let uuid = identity(SharedLibraryId::Uuid(bytes)).unwrap();
            assert_eq!(
                uuid,
                format!("macho 00ab00000000000000000000000000ff {ARCH}")
            );
            let elf = identity(SharedLibraryId::GnuBuildId(vec![0, 0xab, 0xcd])).unwrap();
            assert_eq!(elf, format!("elf 00abcd {ARCH}"));
            assert!(identity(SharedLibraryId::GnuBuildId(vec![])).is_none());
            assert!(identity(SharedLibraryId::Uuid([0; 16])).is_none());
        }
    }
}
