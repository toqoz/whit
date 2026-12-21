pub(super) fn deliver(ips: &[usize], sink: &mut impl FnMut(String) -> bool) -> bool {
    if ips.is_empty() {
        return sink("rust.backtrace 0: <unavailable>".into());
    }
    let mut markers = vec![String::new(); ips.len()];
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    {
        #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
        whit_uniffi::timing::stamp(&whit_uniffi::timing::SCAN);
        images::annotate(ips, &mut markers);
        #[cfg(all(target_os = "ios", target_env = "sim", not(debug_assertions)))]
        whit_uniffi::timing::stamp(&whit_uniffi::timing::SCANNED);
    }

    for (n, marker) in markers.iter_mut().enumerate() {
        if marker.is_empty() {
            marker.push_str("<unavailable>");
        }
        let mut line = format!("rust.backtrace {n}: ");
        line.push_str(marker);
        #[cfg(debug_assertions)]
        debug_names(ips[n], &mut line);
        if !sink(line) {
            return false;
        }
    }
    true
}

// A resolver failure must not stop this worker or lose the other reports.
// In particular, re-entering a poisoned backtrace lock can panic repeatedly.
#[cfg(debug_assertions)]
fn debug_names(ip: usize, line: &mut String) {
    use std::cell::Cell;
    use std::fmt::Write;

    thread_local! {
        static FAILED: Cell<bool> = const { Cell::new(false) };
    }
    if FAILED.get() {
        return;
    }
    let names = std::panic::catch_unwind(|| {
        let mut text = String::new();
        backtrace::resolve(ip as *mut _, |symbol| {
            if text.len() >= 1024 {
                return;
            }
            if !text.is_empty() {
                text.push_str(" <- ");
            }
            if let Some(name) = symbol.name() {
                let _ = write!(text, "{name:#}");
            } else {
                text.push_str("<unknown>");
            }
            if let Some(file) = symbol.filename().and_then(|path| path.file_name()) {
                let _ = write!(text, " at {}", file.to_string_lossy());
                if let Some(n) = symbol.lineno() {
                    let _ = write!(text, ":{n}");
                }
            }
        });
        text
    });
    match names {
        Ok(text) if !text.is_empty() => {
            line.push(' ');
            let text = super::bounded(&text, 1024 - line.len());
            line.push_str(&text.replace(char::is_control, " "));
        }
        Ok(_) => {}
        Err(_) => FAILED.set(true),
    }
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
        let mut found_component = false;
        TargetSharedLibrary::each(|image| {
            let id = LazyCell::new(|| image.id().and_then(identity));
            let slide = image.virtual_memory_bias().0;
            // This function is in the image containing the reporter. It
            // is an entry point, not a return address, so do not subtract 1.
            let anchor = (annotate as *const () as usize).wrapping_sub(slide);
            let component = image
                .segments()
                .filter(Segment::is_code)
                .any(|s| anchor.wrapping_sub(s.stated_virtual_memory_address().0) < s.len());
            found_component |= component;
            let role = if component { "component" } else { "external" };
            for segment in image.segments().filter(Segment::is_code) {
                let start = segment.stated_virtual_memory_address().0;
                for (&ip, line) in ips.iter().zip(&mut *lines) {
                    if let Some(pc) = call_site(ip, slide, start, segment.len()) {
                        if let Some(id) = id.as_ref() {
                            let _ = write!(line, "[whit:v2 {role} {id} {pc:#x}]");
                        } else {
                            let _ = write!(line, "[whit:v2 {role} <unavailable>]");
                        }
                    }
                }
            }
        });
        // A JIT return address need not belong to a file-backed image. We
        // know it is outside this component only after checking all the
        // code ranges of the image containing the reporter.
        if found_component {
            for line in lines.iter_mut().filter(|line| line.is_empty()) {
                line.push_str("[whit:v2 external <unavailable>]");
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[cfg(all(not(miri), target_os = "linux", target_arch = "x86_64"))]
        #[test]
        fn unmapped_return_address_is_outside_the_component() {
            let mut lines = [String::new(), String::new()];
            annotate(&[annotate as *const () as usize + 1, 1], &mut lines);
            assert!(lines[0].starts_with("[whit:v2 component "));
            assert_eq!(lines[1], "[whit:v2 external <unavailable>]");
        }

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
