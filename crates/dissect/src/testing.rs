//! The small files that tests open.

/// Writes a chunk of `kind` with `data` and a fixed CRC.
pub(crate) fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
    bytes.extend(kind);
    bytes.extend(data);
    bytes.extend([0x35, 0xD1, 0xDC, 0xE4]);
    bytes
}

/// Writes a PNG of 640 × 480 RGBA pixels with a `tEXt` chunk and `data` bytes in its `IDAT`.
pub fn png(data: usize) -> Vec<u8> {
    let mut bytes = crate::png::SIGNATURE.to_vec();
    bytes.extend(chunk(b"IHDR", &[0, 0, 2, 0x80, 0, 0, 1, 0xE0, 8, 6, 0, 0, 0]));
    bytes.extend(chunk(b"tEXt", b"Software\0ded 0.9"));
    bytes.extend(chunk(b"IDAT", &vec![0x78; data]));
    bytes.extend(chunk(b"IEND", &[]));
    bytes
}

/// Writes a tar archive of an empty file for each of `names`.
pub fn tar(names: &[&str]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for name in names {
        let mut block = vec![0; 512];
        block[..name.len()].copy_from_slice(name.as_bytes());
        block[100..107].copy_from_slice(b"0000644");
        block[148..156].fill(b' ');
        block[156] = b'0';
        block[257..265].copy_from_slice(b"ustar\x0000");
        let sum: u32 = block.iter().map(|&b| u32::from(b)).sum();
        block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        bytes.extend(block);
    }
    bytes.extend([0; 1024]);
    bytes
}
