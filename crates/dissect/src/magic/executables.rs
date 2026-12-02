use super::{Magic, Order, array, has};

/// The executables and code that only their magic names.
pub(super) const MAGIC: [Magic; 2] =
    [(0, b"BC\xc0\xde", "LLVM bitcode"), (0, b"\xde\xc0\x17\x0b", "LLVM bitcode")];

pub(super) fn elf(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"\x7fELF") {
        return None;
    }
    let order = match head.get(5) {
        Some(1) => Order::Little,
        Some(2) => Order::Big,
        _ => return Some("ELF".into()),
    };
    let mut name = String::from("ELF");
    let kind = match order.u16(head, 16) {
        Some(1) => Some("relocatable"),
        Some(2) => Some("executable"),
        Some(3) => Some("shared object"),
        Some(4) => Some("core file"),
        _ => None,
    };
    if let Some(kind) = kind {
        name.push(' ');
        name.push_str(kind);
    }
    match order.u16(head, 18) {
        None | Some(0) => {}
        Some(machine) => {
            name.push_str(", ");
            match elf_machine(machine) {
                Some(machine) => name.push_str(machine),
                None => name.push_str(&format!("machine {machine:#x}")),
            }
        }
    }
    Some(name)
}

pub(crate) fn elf_machine(machine: u16) -> Option<&'static str> {
    Some(match machine {
        2 => "SPARC",
        3 => "x86",
        8 => "MIPS",
        20 => "PowerPC",
        21 => "PowerPC64",
        22 => "S/390",
        40 => "ARM",
        43 => "SPARC V9",
        50 => "IA-64",
        62 => "x86-64",
        183 => "AArch64",
        243 => "RISC-V",
        247 => "eBPF",
        258 => "LoongArch",
        _ => return None,
    })
}

pub(super) fn mach_o(head: &[u8], _len: u64) -> Option<String> {
    let (_, order) = mach_magic(head)?;
    let mut name = String::from("Mach-O");
    if let Some(kind) = order.u32(head, 12).and_then(mach_kind) {
        name.push(' ');
        name.push_str(kind);
    }
    if let Some(cpu) = order.u32(head, 4) {
        name.push_str(", ");
        name.push_str(&mach_cpu(cpu, order.u32(head, 8)));
    }
    Some(name)
}

/// The width in bits and the byte order of a Mach-O file whose head starts with its magic.
pub(crate) fn mach_magic(head: &[u8]) -> Option<(u32, Order)> {
    Some(match array(head, 0)? {
        [0xfe, 0xed, 0xfa, 0xce] => (32, Order::Big),
        [0xce, 0xfa, 0xed, 0xfe] => (32, Order::Little),
        [0xfe, 0xed, 0xfa, 0xcf] => (64, Order::Big),
        [0xcf, 0xfa, 0xed, 0xfe] => (64, Order::Little),
        _ => return None,
    })
}

/// Reads a Mach-O file's kind from its `filetype`.
pub(crate) fn mach_kind(kind: u32) -> Option<&'static str> {
    Some(match kind {
        1 => "object",
        2 => "executable",
        3 => "fixed VM library",
        4 => "core",
        5 => "preload",
        6 => "dylib",
        7 => "dynamic linker",
        8 => "bundle",
        9 => "dylib stub",
        10 => "debug symbols",
        11 => "kext bundle",
        12 => "fileset",
        13 => "GPU executable",
        14 => "GPU dylib",
        _ => return None,
    })
}

/// The name that Apple's tools give a CPU type and subtype, such as `x86_64h` or `armv7s`.
pub(crate) fn mach_cpu(cpu: u32, subtype: Option<u32>) -> String {
    // The top byte of a subtype contains flags that do not change the architecture.
    let subtype = subtype.map(|subtype| subtype & 0x00ff_ffff);
    let name = match (cpu, subtype) {
        (7, _) => "i386",
        (0x0100_0007, Some(8)) => "x86_64h",
        (0x0100_0007, _) => "x86_64",
        (12, Some(5)) => "armv4t",
        (12, Some(6)) => "armv6",
        (12, Some(7)) => "armv5",
        (12, Some(8)) => "xscale",
        (12, Some(9)) => "armv7",
        (12, Some(10)) => "armv7f",
        (12, Some(11)) => "armv7s",
        (12, Some(12)) => "armv7k",
        (12, Some(13)) => "armv8",
        (12, Some(14)) => "armv6m",
        (12, Some(15)) => "armv7m",
        (12, Some(16)) => "armv7em",
        (12, _) => "arm",
        (0x0100_000c, Some(1)) => "arm64v8",
        (0x0100_000c, Some(2)) => "arm64e",
        (0x0100_000c, Some(3)) => "arm64.x1",
        (0x0100_000c, Some(12)) => "arm64e.x1",
        (0x0100_000c, _) => "arm64",
        (0x0200_000c, _) => "arm64_32",
        (18, _) => "ppc",
        (0x0100_0012, _) => "ppc64",
        _ => return format!("cpu {cpu:#x}"),
    };
    name.into()
}

/// Reads a head that starts with `CAFEBABE`.
///
/// The word after the magic tells them apart. A universal binary has a small count of architectures there, and a
/// class file has its minor and major versions, whose major version is at least 45.
pub(super) fn universal_or_class(head: &[u8], len: u64) -> Option<String> {
    if has(head, 0, b"\xca\xfe\xba\xbe") && Order::Big.u32(head, 4)? >= 45 {
        return java_class(head);
    }
    universal(head, len)?;
    Some("Mach-O universal".into())
}

/// Reads the count of architectures of a universal binary and the width of each of their entries.
///
/// A class file starts with the same magic, and the count is where its version is, so a count of 45 or more is none.
pub(crate) fn universal(head: &[u8], len: u64) -> Option<(u32, u64)> {
    let entry_len: u64 = match array(head, 0)? {
        [0xca, 0xfe, 0xba, 0xbe] => 20,
        [0xca, 0xfe, 0xba, 0xbf] => 32,
        _ => return None,
    };
    let count = Order::Big.u32(head, 4)?;
    (count != 0 && count < 45 && 8 + u64::from(count) * entry_len <= len)
        .then_some((count, entry_len))
}

fn java_class(head: &[u8]) -> Option<String> {
    let Some(major) = Order::Big.u16(head, 6) else {
        return Some("Java class".into());
    };
    Some(match major {
        45..=48 => format!("Java 1.{} class", major - 44),
        49.. => format!("Java {} class", major - 44),
        _ => return None,
    })
}

pub(super) fn pe(head: &[u8], len: u64) -> Option<String> {
    if !head.starts_with(b"MZ") {
        return None;
    }
    let dos = Some(String::from("DOS executable"));
    let Some(offset) = Order::Little.u32(head, 0x3c) else {
        return dos;
    };
    if u64::from(offset) + 24 > len {
        return dos;
    }
    let Ok(offset) = usize::try_from(offset) else {
        return dos;
    };
    // The PE headers may lie past the head, so a file whose offset points there is named only by its magic.
    if offset.saturating_add(4) > head.len() {
        return Some(String::from("MZ executable"));
    }
    // An offset past the head fails this check, so the offsets after it are small and cannot overflow.
    if !has(head, offset, b"PE\0\0") {
        return dos;
    }
    let mut name = String::from("PE");
    match Order::Little.u16(head, offset + 22) {
        Some(flags) if flags & 0x2000 != 0 => name.push_str(" DLL"),
        Some(flags) if flags & 0x0002 != 0 => name.push_str(" executable"),
        _ => {}
    }
    let machine = Order::Little.u16(head, offset + 4).and_then(pe_machine);
    if let Some(machine) = machine {
        name.push_str(", ");
        name.push_str(machine);
    }
    Some(name)
}

/// Names a PE file's `Subsystem`.
pub(crate) fn pe_subsystem(subsystem: u16) -> Option<&'static str> {
    Some(match subsystem {
        1 => "native",
        2 => "GUI",
        3 => "console",
        10 => "EFI application",
        11 => "EFI boot service driver",
        12 => "EFI runtime driver",
        _ => return None,
    })
}

/// Names a COFF file's `Machine`.
pub(crate) fn pe_machine(machine: u16) -> Option<&'static str> {
    Some(match machine {
        0x014c => "x86",
        0x8664 => "x86-64",
        0xaa64 => "ARM64",
        0xa641 => "ARM64EC",
        0x01c0 => "ARM",
        0x01c4 => "ARM Thumb-2",
        0x0200 => "IA-64",
        0x5032 => "RISC-V 32",
        0x5064 => "RISC-V 64",
        0x0ebc => "EFI byte code",
        _ => return None,
    })
}

pub(super) fn wasm(head: &[u8], _len: u64) -> Option<String> {
    if !head.starts_with(b"\0asm") {
        return None;
    }
    // A module's version is 4 bytes, and a component's is 2 bytes before a layer of 1.
    Some(match (Order::Little.u16(head, 6), Order::Little.u32(head, 4)) {
        (Some(1), _) => "WebAssembly component".into(),
        (_, Some(version)) => format!("WebAssembly v{version}"),
        _ => "WebAssembly".into(),
    })
}
