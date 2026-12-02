use super::*;

/// Identifies a format from a head that is the whole file.
fn whole(head: &[u8]) -> Option<String> {
    name(head, head.len() as u64)
}

/// Pads `head` with zeros to at least `len` bytes.
fn padded(head: &[u8], len: usize) -> Vec<u8> {
    let mut bytes = head.to_vec();
    if bytes.len() < len {
        bytes.resize(len, 0);
    }
    bytes
}

/// Asserts that the whole file `head` is described as `expected`.
#[track_caller]
fn assert_format(head: &[u8], expected: &str) {
    assert_eq!(whole(head).as_deref(), Some(expected));
}

/// Writes `bytes` into `head` at `at`, growing it with zeros as needed.
fn put(head: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    if head.len() < at + bytes.len() {
        head.resize(at + bytes.len(), 0);
    }
    head[at..at + bytes.len()].copy_from_slice(bytes);
}

/// Builds a 64-byte ELF header of the given class, byte order, type and machine.
fn elf_header(class: u8, data: u8, kind: u16, machine: u16) -> Vec<u8> {
    let mut head = b"\x7fELF".to_vec();
    head.extend([class, data, 1, 0]);
    head.resize(16, 0);
    let field = |value: u16| if data == 2 { value.to_be_bytes() } else { value.to_le_bytes() };
    head.extend(field(kind));
    head.extend(field(machine));
    head.resize(64, 0);
    head
}

/// Builds a 28-byte Mach-O header, 32-bit or 64-bit, with its magic and fields in `big` or little order.
fn mach_header(bits: u32, big: bool, cpu: u32, subtype: u32, kind: u32) -> Vec<u8> {
    let magic: u32 = if bits == 64 { 0xfeed_facf } else { 0xfeed_face };
    let field = |value: u32| if big { value.to_be_bytes() } else { value.to_le_bytes() };
    [magic, cpu, subtype, kind, 0, 0, 0].into_iter().flat_map(field).collect()
}

/// Builds a universal binary header that contains the given pairs of CPU type and subtype.
fn fat(cpus: &[(u32, u32)]) -> Vec<u8> {
    let mut head = 0xcafe_babe_u32.to_be_bytes().to_vec();
    head.extend((cpus.len() as u32).to_be_bytes());
    for (cpu, subtype) in cpus {
        for field in [*cpu, *subtype, 0x4000, 0x1000, 14] {
            head.extend(field.to_be_bytes());
        }
    }
    head
}

/// Builds a PE file head whose PE header is at `offset`.
fn pe_head(offset: u32, machine: u16, flags: u16, magic: u16, subsystem: u16) -> Vec<u8> {
    let mut head = padded(b"MZ", 0x40);
    put(&mut head, 0x3c, &offset.to_le_bytes());
    let at = offset as usize;
    put(&mut head, at, b"PE\0\0");
    put(&mut head, at + 4, &machine.to_le_bytes());
    put(&mut head, at + 22, &flags.to_le_bytes());
    put(&mut head, at + 24, &magic.to_le_bytes());
    put(&mut head, at + 24 + 68, &subsystem.to_le_bytes());
    padded(&head, at + 24 + 240)
}

/// Builds a zip local file header whose first entry is `entry`.
fn zip_head(method: u16, entry: &[u8], extra: &[u8], data: &[u8]) -> Vec<u8> {
    let mut head = b"PK\x03\x04".to_vec();
    head.extend(20u16.to_le_bytes());
    head.extend(0u16.to_le_bytes());
    head.extend(method.to_le_bytes());
    head.extend([0; 8]);
    head.extend((data.len() as u32).to_le_bytes());
    head.extend((data.len() as u32).to_le_bytes());
    head.extend((entry.len() as u16).to_le_bytes());
    head.extend((extra.len() as u16).to_le_bytes());
    head.extend(entry);
    head.extend(extra);
    head.extend(data);
    head
}

/// Starts a PNG with an IHDR chunk of the given size, depth and color type.
fn png_head(width: u32, height: u32, depth: u8, color: u8) -> Vec<u8> {
    let mut head = b"\x89PNG\r\n\x1a\n".to_vec();
    head.extend(13u32.to_be_bytes());
    head.extend(b"IHDR");
    head.extend(width.to_be_bytes());
    head.extend(height.to_be_bytes());
    head.extend([depth, color, 0, 0, 0]);
    head.extend([0; 4]);
    head
}

/// Builds a RIFF file of the form `form` whose first chunk is `id` with `data`.
fn riff_head(form: &[u8; 4], id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut head = b"RIFF".to_vec();
    head.extend(1000u32.to_le_bytes());
    head.extend(form);
    head.extend(id);
    head.extend((data.len() as u32).to_le_bytes());
    head.extend(data);
    head
}

/// An `ftyp` box with the major brand `major` and the compatible brands `compatible`.
fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
    let mut head = ((16 + 4 * compatible.len()) as u32).to_be_bytes().to_vec();
    head.extend(b"ftyp");
    head.extend(major);
    head.extend(0u32.to_be_bytes());
    for brand in compatible {
        head.extend(*brand);
    }
    head
}

/// Builds a head of every format that the tests name, for the tests that cut and corrupt them.
fn samples() -> Vec<Vec<u8>> {
    let mut tar = padded(b"hello.txt", 512);
    put(&mut tar, 257, b"ustar\x0000");
    vec![
        elf_header(2, 1, 3, 62),
        elf_header(1, 2, 2, 8),
        mach_header(64, false, 0x0100_000c, 0, 2),
        fat(&[(0x0100_0007, 3), (0x0100_000c, 0)]),
        b"\xca\xfe\xba\xbe\0\0\0\x34".to_vec(),
        pe_head(0x80, 0x8664, 0x2022, 0x20b, 2),
        zip_head(0, b"mimetype", b"", b"application/epub+zip"),
        zip_head(8, b"META-INF/", b"\xfe\xca\0\0", b""),
        tar,
        b"!<arch>\ndebian-binary   ".to_vec(),
        png_head(640, 480, 8, 6),
        b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xc0\0\x11\x08\x01\xe0\x02\x80\x03".to_vec(),
        b"GIF89a\x0a\0\x14\0".to_vec(),
        riff_head(b"WEBP", b"VP8X", b"\x02\0\0\0\x3f\x01\0\xef\0\0"),
        riff_head(b"WAVE", b"fmt ", b"\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0"),
        ftyp(b"mif1", &[b"mif1", b"heic"]),
        b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x42\xf0".to_vec(),
        b"ID3\x04\0\0\0\0\0\0\xff\xfb\x90\x64".to_vec(),
        b"\0asm\x01\0\0\0".to_vec(),
        b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x10\0\0\0\xf0\xff\xff\xff\x01\0\x18\0".to_vec(),
        b"\0\0\x01\0\x01\0\x20\x20\0\0\x01\0\x20\0".to_vec(),
        b"\0\x01\0\0\0\x0c\0\x80".to_vec(),
        b"FORM\0\0\0\x2eAIFFCOMM\0\0\0\x12\0\x02\0\x01\x58\x88\0\x10\x40\x0e\xac\x44".to_vec(),
        b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm\x15\x49\xa9\x66\x8b\x44\x89\x88\x40".to_vec(),
    ]
}

#[test]
fn elf_names_its_type_and_machine() {
    assert_format(&elf_header(2, 1, 3, 62), "ELF shared object, x86-64");
    assert_format(&elf_header(2, 1, 1, 183), "ELF relocatable, AArch64");
    assert_format(&elf_header(1, 2, 2, 8), "ELF executable, MIPS");
    assert_format(&elf_header(1, 1, 4, 3), "ELF core file, x86");
    assert_format(&elf_header(2, 1, 2, 243), "ELF executable, RISC-V");
    assert_format(&elf_header(2, 2, 3, 0x1234), "ELF shared object, machine 0x1234");
}

#[test]
fn elf_cut_short_names_what_its_head_contains() {
    assert_format(b"\x7fELF", "ELF");
    assert_format(b"\x7fELF\x02", "ELF");
    assert_format(&elf_header(2, 1, 3, 62)[..17], "ELF");
    assert_format(&elf_header(2, 1, 3, 62)[..19], "ELF shared object");
}

#[test]
fn mach_o_names_its_type_and_cpu_in_either_byte_order() {
    let arm = mach_header(64, false, 0x0100_000c, 0, 2);
    assert_format(&arm, "Mach-O executable, arm64");
    let arm64e = mach_header(64, false, 0x0100_000c, 0x8000_0002, 6);
    assert_format(&arm64e, "Mach-O dylib, arm64e");
    let intel = mach_header(64, false, 0x0100_0007, 3, 8);
    assert_format(&intel, "Mach-O bundle, x86_64");
    let haswell = mach_header(64, false, 0x0100_0007, 8, 2);
    assert_format(&haswell, "Mach-O executable, x86_64h");
    assert_format(&mach_header(32, false, 7, 3, 1), "Mach-O object, i386");
    assert_format(&mach_header(32, false, 12, 11, 2), "Mach-O executable, armv7s");
    let ppc = mach_header(32, true, 18, 0, 1);
    assert_format(&ppc, "Mach-O object, ppc");
    assert_format(&b"\xcf\xfa\xed\xfe"[..], "Mach-O");
}

#[test]
fn universal_binary_has_a_short_name_for_any_count_of_architectures() {
    assert_eq!(name(&fat(&[(7, 3)]), 1 << 20).as_deref(), Some("Mach-O universal"));
    assert_eq!(name(&fat(&[(7, 3); 8]), 1 << 20).as_deref(), Some("Mach-O universal"));
}

#[test]
fn cafebabe_with_a_small_count_is_universal_and_with_a_version_is_java() {
    assert_format(b"\xca\xfe\xba\xbe\0\0\0\x34", "Java 8 class");
    assert_format(b"\xca\xfe\xba\xbe\0\0\0\x41", "Java 21 class");
    assert_format(b"\xca\xfe\xba\xbe\0\x03\0\x2d", "Java 1.1 class");
    assert_eq!(name(&fat(&[(7, 3)]), 1 << 20).as_deref(), Some("Mach-O universal"));
}

#[test]
fn cafebabe_without_a_count_or_with_architectures_past_the_file_has_no_name() {
    assert_eq!(whole(b"\xca\xfe\xba\xbe"), None);
    assert_eq!(whole(b"\xca\xfe\xba\xbe\0\0\0\x02"), None);
    assert_eq!(whole(b"\xca\xfe\xba\xbe\0\0\0\0"), None);
}

#[test]
fn pe_names_its_type_and_machine() {
    let dll = pe_head(0x80, 0x8664, 0x2022, 0x20b, 2);
    assert_format(&dll, "PE DLL, x86-64");
    let exe = pe_head(0xe8, 0x14c, 0x0102, 0x10b, 3);
    assert_format(&exe, "PE executable, x86");
    let arm = pe_head(0x80, 0xaa64, 0x0022, 0x20b, 10);
    assert_format(&arm, "PE executable, ARM64");
}

#[test]
fn mz_is_dos_only_where_the_head_shows_no_pe_header_at_its_offset() {
    assert_format(b"MZ", "DOS executable");
    assert_format(&padded(b"MZ", 0x40), "DOS executable");
    let far = pe_head(0x2000, 0x8664, 0x0022, 0x20b, 3);
    assert_eq!(name(&far[..HEAD], far.len() as u64).as_deref(), Some("MZ executable"));
    let mut hostile = padded(b"MZ", 0x40);
    put(&mut hostile, 0x3c, &u32::MAX.to_le_bytes());
    assert_eq!(name(&hostile, u64::MAX).as_deref(), Some("MZ executable"));
    let tiny = pe_head(0x0c, 0x8664, 0x0022, 0x20b, 3);
    assert_format(&tiny, "PE executable, x86-64");
}

#[test]
fn pe_cut_mid_header_names_what_its_head_contains() {
    let dll = pe_head(0x80, 0x8664, 0x2022, 0x20b, 2);
    assert_eq!(name(&dll[..0x84], dll.len() as u64).as_deref(), Some("PE"));
    assert_eq!(name(&dll[..0x98], dll.len() as u64).as_deref(), Some("PE DLL, x86-64"));
}

#[test]
fn zip_names_its_kind_from_its_first_entry() {
    assert_format(&zip_head(8, b"src/main.rs", b"", b""), "Zip archive");
    assert_format(&padded(b"PK\x05\x06", 22), "Zip archive, empty");
    let epub = zip_head(0, b"mimetype", b"", b"application/epub+zip");
    assert_format(&epub, "EPUB");
    let odt = zip_head(0, b"mimetype", b"", b"application/vnd.oasis.opendocument.text");
    assert_format(&odt, "OpenDocument");
    let jar = zip_head(8, b"META-INF/", b"\xfe\xca\0\0", b"");
    assert_format(&jar, "JAR");
    let docx = zip_head(8, b"[Content_Types].xml", b"", b"");
    assert_format(&docx, "Office Open XML");
    assert_format(b"PK\x03\x04", "Zip archive");
    assert_format(&epub[..40], "Zip archive");
    assert_format(&zip_head(0, b"mimetype", b"", b""), "Zip archive");
}

#[test]
fn compressed_data_names_its_compressor() {
    assert_format(b"\x1f\x8b\x08\0", "gzip");
    assert_format(b"BZh91AY&SY", "bzip2");
    assert_format(b"BZh1", "bzip2");
    assert_eq!(whole(b"BZh9 is not a stream"), None);
    assert_format(b"\xfd7zXZ\0\0\x04", "XZ");
    assert_format(b"\x28\xb5\x2f\xfd\x04\0", "Zstandard");
    assert_format(b"\x04\x22\x4d\x18\x64\x40", "LZ4");
    assert_format(b"\x02\x21\x4c\x18", "LZ4 legacy");
}

#[test]
fn skippable_frames_first_name_the_format_of_the_frame_after_them() {
    let skip = b"\x50\x2a\x4d\x18\x04\0\0\0\x01\x02\x03\x04\x5e\x2a\x4d\x18\0\0\0\0";
    assert_format(&[&skip[..], b"\x28\xb5\x2f\xfd\x04\0"].concat(), "Zstandard");
    assert_format(&[&skip[..], b"\x04\x22\x4d\x18\x64\x40"].concat(), "LZ4");
    assert_eq!(whole(&[&skip[..], b"\x1f\x8b\x08\0"].concat()), None);
    let mut far = b"\x50\x2a\x4d\x18\0\x10\0\0".to_vec();
    far.resize(HEAD, 0);
    assert_eq!(name(&far, 1 << 20), None);
}

#[test]
fn archives_name_their_kind_and_version() {
    assert_format(b"7z\xbc\xaf\x27\x1c\0\x04", "7-Zip v0.4");
    assert_format(b"7z\xbc\xaf\x27\x1c", "7-Zip");
    assert_format(b"Rar!\x1a\x07\0", "RAR v4");
    assert_format(b"Rar!\x1a\x07\x01\0", "RAR v5");
    assert_format(b"!<arch>\n", "ar archive");
    assert_format(b"!<arch>\n/               0", "ar archive");
    assert_format(b"!<arch>\ndebian-binary   ", "Debian package");
}

#[test]
fn tar_is_told_by_its_ustar_magic() {
    let mut posix = padded(b"hello.txt", 512);
    put(&mut posix, 257, b"ustar\x0000");
    assert_format(&posix, "POSIX tar");
    let mut gnu = padded(b"hello.txt", 512);
    put(&mut gnu, 257, b"ustar  \0");
    assert_format(&gnu, "GNU tar");
    assert_eq!(whole(&posix[..260]), None);
}

#[test]
fn png_names_its_size_depth_and_color() {
    assert_format(&png_head(640, 480, 8, 6), "PNG, 640 × 480, 8-bit RGBA");
    assert_format(&png_head(1, 2, 1, 0), "PNG, 1 × 2, 1-bit grayscale");
    assert_format(b"\x89PNG\r\n\x1a\n", "PNG");
    assert_format(&png_head(640, 480, 8, 6)[..22], "PNG");
    let mut long = png_head(640, 480, 8, 6);
    long[11] = 14;
    assert_format(&long, "PNG");
}

#[test]
fn jpeg_names_its_size_from_its_frame_header() {
    let head = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xc0\0\x11\x08\x01\xe0\x02\x80\x03";
    assert_format(head, "JPEG, 640 × 480");
    let progressive = b"\xff\xd8\xff\xc2\0\x11\x08\0\x20\0\x10\x03";
    assert_format(progressive, "JPEG, 16 × 32, progressive");
    assert_format(b"\xff\xd8\xff", "JPEG");
    assert_format(&head[..24], "JPEG");
    assert_format(b"\xff\xd8\xff\xe0\0\0\0\0", "JPEG");
    assert_format(b"\xff\xd8\xff\xc0\0\x11\x08\0\0\x02\x80\x03", "JPEG");
    let hierarchical =
        b"\xff\xd8\xff\xde\0\x0b\x08\0\x64\0\xc8\x01\xff\xc2\0\x0b\x08\0\x32\0\x64\x01";
    assert_format(hierarchical, "JPEG, 200 × 100");
}

#[test]
fn gif_names_its_version_and_size() {
    assert_format(b"GIF89a\x0a\0\x14\0", "GIF89a, 10 × 20");
    assert_format(b"GIF87a", "GIF87a");
    assert_eq!(whole(b"GIF88a"), None);
}

#[test]
fn webp_names_its_size_in_each_encoding() {
    let lossy = riff_head(b"WEBP", b"VP8 ", b"\x30\x01\0\x9d\x01\x2a\x40\x01\xf0\0");
    assert_format(&lossy, "WebP, 320 × 240");
    let lossless = riff_head(b"WEBP", b"VP8L", &[0x2f, 0x3f, 0xc1, 0x3b, 0]);
    assert_format(&lossless, "WebP, 320 × 240, lossless");
    let extended = riff_head(b"WEBP", b"VP8X", b"\x02\0\0\0\x3f\x01\0\xef\0\0");
    assert_format(&extended, "WebP, 320 × 240, animated");
    assert_format(b"RIFF\0\0\0\0WEBP", "WebP");
}

#[test]
fn riff_names_wave_and_avi() {
    let wave = riff_head(b"WAVE", b"fmt ", b"\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0");
    assert_format(&wave, "WAV, PCM, 16-bit, stereo, 44100 Hz");
    let mut late = riff_head(b"WAVE", b"JUNK", b"abc");
    late.push(0);
    late.extend(b"fmt \x10\0\0\0\x03\0\x01\0\x80\xbb\0\0\0\0\0\0\x04\0\x20\0");
    assert_format(&late, "WAV, IEEE float, 32-bit, mono, 48000 Hz");
    assert_format(b"RIFF\0\0\0\0WAVE", "WAV");
    assert_format(b"RIFF\0\0\0\0AVI LIST", "AVI");
    assert_format(b"RIFF", "RIFF");
}

#[test]
fn bmp_needs_a_header_size_that_the_format_defines() {
    let head = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x10\0\0\0\xf0\xff\xff\xff\x01\0\x18\0";
    assert_format(head, "BMP, 16 × 16, 24-bit");
    let core = b"BM\0\0\0\0\0\0\0\0\x1a\0\0\0\x0c\0\0\0\x20\0\x08\0\x01\0\x08\0";
    assert_format(core, "BMP, 32 × 8, 8-bit");
    assert_eq!(whole(b"BM"), None);
    assert_eq!(whole(b"BMW is a car maker, not a bitmap."), None);
}

#[test]
fn tiff_and_icons_name_their_kind() {
    assert_format(b"II*\0\x08\0\0\0", "TIFF");
    assert_format(b"MM\0*\0\0\0\x08", "TIFF");
    assert_format(b"II+\0", "BigTIFF");
    assert_format(b"\0\0\x01\0\x01\0\x20\x20\0\0\x01\0\x20\0", "Windows icon, 32 × 32");
    assert_format(b"\0\0\x01\0\x01\0\0\0\0\0", "Windows icon, 256 × 256");
    assert_format(b"\0\0\x01\0\x03\0\x10\x10\0\0", "Windows icon, 3 images");
    assert_format(b"\0\0\x02\0\x01\0\x20\x20\0\0", "Windows cursor, 32 × 32");
    assert_eq!(whole(b"\0\0\x01\0"), None);
    assert_eq!(whole(b"\0\0\x01\0\0\0\x20\x20\0\0"), None);
}

#[test]
fn iso_media_is_named_by_its_brands() {
    assert_format(&ftyp(b"heic", &[b"mif1", b"heic"]), "HEIC");
    assert_format(&ftyp(b"mif1", &[b"mif1", b"heic"]), "HEIC");
    assert_format(&ftyp(b"avif", &[b"avif", b"mif1"]), "AVIF");
    assert_format(&ftyp(b"mif1", &[b"avif"]), "AVIF");
    assert_format(&ftyp(b"mif1", &[]), "HEIF");
    assert_format(&ftyp(b"qt  ", &[b"qt  "]), "QuickTime");
    assert_format(&ftyp(b"isom", &[b"isom", b"mp41"]), "MPEG-4");
    assert_format(&ftyp(b"M4A ", &[]), "MPEG-4 audio");
    assert_format(&ftyp(b"3gp5", &[]), "3GPP");
    assert_format(b"\0\0\0\x20ftyp", "ISO media");
}

#[test]
fn iso_media_without_ftyp_is_named_by_its_first_box() {
    assert_format(b"\0\0\0\x08wide\0\0\0\x08mdat", "MPEG-4");
    assert_format(b"\0\0\0\x08free", "MPEG-4");
    assert_format(b"\0\0\0\x18styp", "MPEG-4 segment");
    assert_format(b"\0\0\0\x2Csidx", "MPEG-4 segment");
    assert_format(b"\0\0\0\x10moof", "MPEG-4 segment");
    assert_eq!(whole(b"\0\0\0\x04moov"), None);
}

#[test]
fn pdf_names_its_version() {
    assert_format(b"%PDF-1.7\n%\xe2\xe3", "PDF v1.7");
    assert_format(b"%PDF-2.0", "PDF v2.0");
    assert_format(b"%PDF-", "PDF");
}

#[test]
fn flac_names_its_stream_info() {
    let head = b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x42\xf0";
    assert_format(head, "FLAC, 16-bit, stereo, 44100 Hz");
    assert_format(b"fLaC", "FLAC");
    assert_format(&head[..20], "FLAC");
}

#[test]
fn ogg_names_the_codec_of_its_first_packet() {
    let page = |packet: &[u8]| {
        let mut head = b"OggS\0\x02".to_vec();
        head.resize(26, 0);
        head.push(1);
        head.push(packet.len() as u8);
        head.extend(packet);
        head
    };
    assert_format(&page(b"\x01vorbis\0\0\0\0"), "Ogg Vorbis");
    assert_format(&page(b"OpusHead\x01\x02"), "Ogg Opus");
    assert_format(&page(b"\x80theora"), "Ogg Theora");
    assert_format(&page(b"unknown"), "Ogg");
    assert_format(b"OggS\0", "Ogg");
}

#[test]
fn id3_calls_its_audio_mp3_when_a_layer_three_frame_follows_and_times_it_only_at_a_constant_rate() {
    let mut head = b"ID3\x04\0\0\0\0\0\0".to_vec();
    for _ in 0..300 {
        head.extend(b"\xff\xfb\x90\x64");
        head.resize(head.len() + 413, 0);
    }
    assert_format(&head, "MP3, 0:08");
    // A second frame at 160 kbit/s shows a varying rate, so the size gives no length.
    head[10 + 417 + 2] = 0xa0;
    assert_format(&head, "MP3");
    head.truncate(10 + 417);
    head.resize(10 + 417 * 300, 0);
    assert_format(&head, "MP3");
    assert_format(b"ID3\x03\0\0\0\0\0\x02ab\xff\xfb", "MP3");
    assert_format(b"ID3\x03\0\0\0\0\x7f\x7f", "ID3 audio");
    assert_format(b"ID3\x04\0\0\0\0\0\0\xff\xf1", "ID3 audio");
    assert_format(b"ID3", "ID3 audio");
}

#[test]
fn mpeg_audio_reads_xing_after_a_crc_free_format_and_a_footer_of_version_2_4_only() {
    let mut frame = vec![0xff, 0xfa, 0x90, 0x64, 0xab, 0xcd];
    frame.resize(36, 0);
    frame.extend(b"Xing\0\0\0\x01");
    frame.extend(3000u32.to_be_bytes());
    frame.resize(417, 0);
    frame.extend(&frame.clone()[..4]);
    assert_format(&frame, "MP3, 128 kbit/s, 44100 Hz, joint stereo, 1:18");
    let mut free = vec![0xff, 0xfb, 0x00, 0x64];
    free.resize(300, 0);
    assert_format(&free.repeat(2), "MP3, free format, 44100 Hz, joint stereo");
    let mut tagged = b"ID3\x03\0\x10\0\0\0\0".to_vec();
    tagged.extend(&frame);
    assert_format(&tagged, "MP3, 1:18");
}

#[test]
fn audio_and_video_name_their_length_where_the_head_gives_it() {
    let mut wave =
        riff_head(b"WAVE", b"fmt ", b"\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0");
    wave.extend(b"data");
    wave.extend((176_400u32 * 3).to_le_bytes());
    wave.resize(wave.len() + 176_400 * 3, 0);
    assert_format(&wave, "WAV, PCM, 16-bit, stereo, 44100 Hz, 0:03");
    let mut flac = b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x42\xf0".to_vec();
    flac.extend(132_300u32.to_be_bytes());
    assert_format(&flac, "FLAC, 16-bit, stereo, 44100 Hz, 0:03");
    let mut movie = ftyp(b"isom", &[b"isom"]);
    movie.extend(116u32.to_be_bytes());
    movie.extend(b"moov");
    movie.extend(108u32.to_be_bytes());
    movie.extend(b"mvhd\0\0\0\0\0\0\0\0\0\0\0\0");
    movie.extend(600u32.to_be_bytes());
    movie.extend((600u32 * 192).to_be_bytes());
    assert_format(&movie, "MPEG-4, 3:12");
}

#[test]
fn a_fragmented_movie_takes_its_length_from_mehd_and_a_length_of_0_or_all_ones_is_unknown() {
    let movie = |version: u8, duration: &[u8], mvex: &[u8]| {
        let mut mvhd = vec![version, 0, 0, 0];
        mvhd.resize(if version == 1 { 20 } else { 12 }, 0);
        mvhd.extend(1000u32.to_be_bytes());
        mvhd.extend(duration);
        mvhd.resize(mvhd.len() + 80, 0);
        let mut moov = ((mvhd.len() + 8) as u32).to_be_bytes().to_vec();
        moov.extend(b"mvhd");
        moov.extend(mvhd);
        moov.extend(((mvex.len() + 8) as u32).to_be_bytes());
        moov.extend(b"mvex");
        moov.extend(mvex);
        let mut head = ftyp(b"iso6", &[b"iso6"]);
        head.extend(((moov.len() + 8) as u32).to_be_bytes());
        head.extend(b"moov");
        head.extend(moov);
        head
    };
    let mehd = b"\0\0\0\x10mehd\0\0\0\0\0\0\x13\x88";
    assert_format(&movie(0, &[0; 4], mehd), "MPEG-4, 0:05");
    assert_format(&movie(0, &[0; 4], b""), "MPEG-4");
    assert_format(&movie(0, &[0xFF; 4], b""), "MPEG-4");
    assert_format(&movie(1, &[0xFF; 8], b""), "MPEG-4");
    assert_format(&movie(1, &3000u64.to_be_bytes(), b""), "MPEG-4, 0:03");
}

#[test]
fn aiff_matroska_and_bare_frames_name_their_format() {
    let mut aiff = b"FORM\0\0\0\x2eAIFFCOMM\0\0\0\x12\0\x02".to_vec();
    aiff.extend(88_200u32.to_be_bytes());
    aiff.extend([0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    assert_format(&aiff, "AIFF, 16-bit, stereo, 44100 Hz, 0:02");
    assert_format(b"FORM\0\0\0\x04AIFC", "AIFF-C");
    let mut webm = b"\x1a\x45\xdf\xa3\x87\x42\x82\x84webm".to_vec();
    webm.extend(b"\x18\x53\x80\x67\x01\xff\xff\xff\xff\xff\xff\xff\x15\x49\xa9\x66\x8b");
    webm.extend(b"\x44\x89\x88");
    webm.extend(65_000f64.to_be_bytes());
    assert_format(&webm, "WebM, 1:05");
    assert_format(b"\x1a\x45\xdf\xa3\x80", "Matroska");
    let mut mp3 = vec![0xff, 0xfb, 0x90, 0x64];
    mp3.resize(417, 0);
    let mp3 = mp3.repeat(2);
    assert_format(&mp3, "MP3, 128 kbit/s, 44100 Hz, joint stereo, 0:00");
    let mut aac = vec![0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc];
    aac.resize(16, 0);
    assert_format(&aac.repeat(2), "AAC, LC core, 44100 Hz, stereo");
    assert_eq!(whole(&[0xff, 0xfb, 0x90, 0x64, 0, 0, 0, 0]), None);
}

#[test]
fn matroska_reads_its_length_from_the_elements_of_info_and_not_from_bytes_that_look_like_them() {
    let element = |id: &[u8], data: &[u8]| {
        let mut bytes = id.to_vec();
        bytes.push(0x40 | (data.len() >> 8) as u8);
        bytes.push(data.len() as u8);
        bytes.extend(data);
        bytes
    };
    let file = |before: &[u8], info: &[u8]| {
        let mut head = element(b"\x1a\x45\xdf\xa3", &element(b"\x42\x82", b"matroska"));
        head.extend(b"\x18\x53\x80\x67\x01\xff\xff\xff\xff\xff\xff\xff");
        head.extend(before);
        head.extend(element(b"\x15\x49\xa9\x66", info));
        head
    };
    // A Seek names the ID of Info, and a long Title and a scale of 2 ms come before and after the Duration.
    let seek = element(b"\x4d\xbb", &element(b"\x53\xab", b"\x15\x49\xa9\x66"));
    let mut info = element(b"\x7b\xa9", &[b'a'; 300]);
    info.extend(element(b"\x44\x89", &30_000f64.to_be_bytes()));
    info.extend(element(b"\x2a\xd7\xb1", &[0x1e, 0x84, 0x80]));
    assert_format(&file(&element(b"\x11\x4d\x9b\x74", &seek), &info), "Matroska, 1:00");
    // An Info that the head does not hold whole gives no length.
    let void = element(b"\xec", &[0; 4000]);
    assert_eq!(whole(&file(&void, &info)[..HEAD]).as_deref(), Some("Matroska"));
    let mut webm = element(b"\x1a\x45\xdf\xa3", &element(b"\x42\x82", b"webm"));
    webm.extend(b"\x18\x53\x80\x67\x80");
    assert_format(&webm, "WebM");
}

#[test]
fn data_formats_name_their_kind_and_version() {
    assert_format(b"SQLite format 3\0\x10\0", "SQLite 3");
    assert_format(b"\0asm\x01\0\0\0", "WebAssembly v1");
    assert_format(b"\0asm\x0d\0\x01\0", "WebAssembly component");
    assert_format(b"\0asm\x01\0\x02\0", "WebAssembly v131073");
    assert_format(b"\0asm", "WebAssembly");
    assert_format(b"PAR1\x15\x04", "Parquet");
    assert_format(b"ARROW1\0\0\xff\xff\xff\xff", "Arrow IPC");
    assert_format(b"BC\xc0\xde\x35\x14", "LLVM bitcode");
    assert_format(b"\xde\xc0\x17\x0b\0\0\0\0", "LLVM bitcode");
}

#[test]
fn fonts_name_their_kind() {
    assert_format(b"\0\x01\0\0\0\x0c\0\x80", "TrueType font");
    assert_format(b"true\0\x01", "TrueType font");
    assert_format(b"OTTO\0\x0a", "OpenType font");
    assert_format(b"wOFF\0\x01\0\0", "WOFF font");
    assert_format(b"wOF2OTTO", "WOFF2 font");
    assert_format(b"ttcf\0\x02\0\0\0\0\0\x04", "TrueType collection");
    assert_eq!(whole(b"\0\x01\0\0"), None);
    assert_eq!(whole(b"\0\x01\0\0\0\0"), None);
}

#[test]
fn unknown_and_empty_heads_have_no_name() {
    assert_eq!(whole(b""), None);
    assert_eq!(whole(b"fn main() {}\n"), None);
    assert_eq!(whole(&[0; HEAD]), None);
}

#[test]
fn every_prefix_of_every_sample_is_read_without_panicking() {
    for sample in samples() {
        for end in 0..=sample.len() {
            for len in [0, end as u64, sample.len() as u64, u64::MAX] {
                let _ = name(&sample[..end], len);
            }
        }
    }
}

#[test]
fn hostile_fields_are_read_without_panicking() {
    for sample in samples() {
        for at in 0..sample.len() {
            for byte in [0x00, 0x7f, 0x80, 0xff] {
                let mut head = sample.clone();
                head[at] = byte;
                let _ = name(&head, u64::MAX);
            }
        }
    }
}

#[test]
fn a_head_longer_than_head_is_read_only_to_head() {
    let mut long = vec![0; HEAD + 100];
    put(&mut long, HEAD, b"\x7fELF");
    assert_eq!(whole(&long), None);
}

#[test]
fn size_reads_a_png_a_jpeg_and_a_gif_but_nothing_else() {
    assert_eq!(size(&png_head(640, 480, 8, 6)), Some((640, 480)));
    let jpeg = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xc0\0\x11\x08\x01\xe0\x02\x80\x03";
    assert_eq!(size(jpeg), Some((640, 480)));
    assert_eq!(size(b"GIF89a\x0a\0\x14\0"), Some((10, 20)));
    assert_eq!(size(&riff_head(b"WEBP", b"VP8X", b"\x02\0\0\0\x3f\x01\0\xef\0\0")), None);
    assert_eq!(size(b"\0\0\0\0\0\0\0\0\0\0\0\0IHDR\0\0\0\x01\0\0\0\x01"), None);
}

#[test]
fn a_caf_names_its_format_and_length_from_its_head() {
    let mut caf = b"caff\0\x01\0\0desc".to_vec();
    caf.extend(32u64.to_be_bytes());
    caf.extend(44_100f64.to_be_bytes());
    caf.extend(b"lpcm");
    for n in [0u32, 4, 1, 2, 16] {
        caf.extend(n.to_be_bytes());
    }
    caf.extend(b"data");
    caf.extend((4u64 + 4 * 88_200).to_be_bytes());
    assert_format(&caf, "CAF, PCM, 16-bit, stereo, 44100 Hz, 0:02");
    assert_format(b"caff\0\x01\0\0", "CAF");
}

#[test]
fn a_caf_whose_data_runs_to_the_end_of_the_file_names_its_float_and_its_length() {
    let mut caf = b"caff\0\x01\0\0desc".to_vec();
    caf.extend(32u64.to_be_bytes());
    caf.extend(44_100f64.to_be_bytes());
    caf.extend(b"lpcm");
    for n in [3u32, 8, 1, 2, 32] {
        caf.extend(n.to_be_bytes());
    }
    caf.extend(b"data");
    caf.extend(u64::MAX.to_be_bytes());
    caf.resize(caf.len() + 4 + 8 * 88_200, 0);
    assert_format(&caf, "CAF, IEEE float, 32-bit, stereo, 44100 Hz, 0:02");
}

/// Writes an AIFF-C head of stereo at 44,100 Hz whose `COMM` chunk counts `frames` of `compression`.
fn aiff_c(frames: u32, bits: u16, compression: &[u8; 4]) -> Vec<u8> {
    let mut aifc = b"FORM\0\0\0\x24AIFCCOMM\0\0\0\x18\0\x02".to_vec();
    aifc.extend(frames.to_be_bytes());
    aifc.extend(bits.to_be_bytes());
    aifc.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    aifc.extend(compression);
    aifc.extend([0, 0]);
    aifc
}

#[test]
fn an_aiff_c_names_its_codec_and_counts_ima4_in_packets_of_64_frames() {
    // `afconvert -d ima4` writes 2,068 packets for 3 s, which `afinfo` gives as 3.001179 s.
    assert_format(&aiff_c(2068, 0, b"ima4"), "AIFF-C, IMA 4:1 ADPCM, stereo, 44100 Hz, 0:03");
    let sowt = "AIFF-C, little-endian PCM, 16-bit, stereo, 44100 Hz, 0:03";
    assert_format(&aiff_c(132_300, 16, b"sowt"), sowt);
    assert_format(&aiff_c(132_300, 16, b"NONE"), "AIFF-C, 16-bit, stereo, 44100 Hz, 0:03");
    assert_format(&aiff_c(132_300, 8, b"MAC3"), "AIFF-C, “MAC3”, 8-bit, stereo, 44100 Hz");
}

#[test]
fn an_extensible_wave_names_the_codec_of_its_sub_format() {
    let mut format =
        b"\xFE\xFF\x02\0\x44\xac\0\0\x20\x62\x05\0\x08\0\x20\0\x16\0\x20\0\x03\0\0\0".to_vec();
    format.extend(b"\x03\0\0\0\0\0\x10\0\x80\0\0\xAA\0\x38\x9B\x71");
    let wave = riff_head(b"WAVE", b"fmt ", &format);
    assert_format(&wave, "WAV, IEEE float, 32-bit, stereo, 44100 Hz");
    format[28] = 0x99;
    assert_format(&riff_head(b"WAVE", b"fmt ", &format), "WAV, 32-bit, stereo, 44100 Hz");
}

#[test]
fn an_rf64_wave_takes_the_size_of_its_data_from_ds64() {
    let mut wave = b"RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0".to_vec();
    wave.extend(0u64.to_le_bytes());
    wave.extend(352_800u64.to_le_bytes());
    wave.extend(88_200u64.to_le_bytes());
    wave.extend(0u32.to_le_bytes());
    wave.extend(b"fmt \x10\0\0\0\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0");
    wave.extend(b"data\xFF\xFF\xFF\xFF");
    wave.resize(wave.len() + 352_800 + 1000, 0);
    assert_format(&wave, "WAV, PCM, 16-bit, stereo, 44100 Hz, 0:02");
    assert_eq!(whole(b"RF64\xFF\xFF\xFF\xFFAVI "), None);
}

#[test]
fn a_compressed_wave_takes_its_length_from_fact_and_not_from_its_byte_rate() {
    let mut wave =
        riff_head(b"WAVE", b"fmt ", b"\x02\0\x01\0\x40\x1f\0\0\x00\x10\0\0\0\x01\x04\0\0\0");
    wave.extend(b"fact\x04\0\0\0\x80\x3E\0\0data\x00\x10\0\0");
    wave.resize(wave.len() + 4096, 0);
    assert_format(&wave, "WAV, Microsoft ADPCM, 4-bit, mono, 8000 Hz, 0:02");
    let mut mp3 = riff_head(b"WAVE", b"fmt ", b"\x55\0\x01\0\x40\x1f\0\0\xE8\x03\0\0\x01\0\0\0");
    mp3.extend(b"data\xA0\x0F\0\0");
    mp3.resize(mp3.len() + 4000, 0);
    assert_format(&mp3, "WAV, MPEG Layer 3, mono, 8000 Hz");
}
