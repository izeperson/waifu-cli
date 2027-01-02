use waifu::{get_image_dimensions, looks_like_image};

#[test]
fn reads_png_dimensions_and_signature() {
    let mut bytes = vec![0; 24];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes[16..20].copy_from_slice(&640u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&480u32.to_be_bytes());

    assert_eq!(get_image_dimensions(&bytes), Some((640, 480)));
    assert!(looks_like_image(&bytes));
}

#[test]
fn reads_gif_dimensions() {
    let mut bytes = vec![0; 10];
    bytes[..6].copy_from_slice(b"GIF89a");
    bytes[6..8].copy_from_slice(&320u16.to_le_bytes());
    bytes[8..10].copy_from_slice(&200u16.to_le_bytes());

    assert_eq!(get_image_dimensions(&bytes), Some((320, 200)));
    assert!(looks_like_image(&bytes));
}

#[test]
fn reads_jpeg_dimensions_from_sof_marker() {
    let bytes = [0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x01, 0x2c, 0x02, 0x58];

    assert_eq!(get_image_dimensions(&bytes), Some((600, 300)));
    assert!(looks_like_image(&bytes));
}

#[test]
fn reads_extended_webp_dimensions() {
    let mut bytes = vec![0; 30];
    bytes[..4].copy_from_slice(b"RIFF");
    bytes[8..12].copy_from_slice(b"WEBP");
    bytes[12..16].copy_from_slice(b"VP8X");
    bytes[24..27].copy_from_slice(&[319u16 as u8, (319u16 >> 8) as u8, 0]);
    bytes[27..30].copy_from_slice(&[179u16 as u8, (179u16 >> 8) as u8, 0]);

    assert_eq!(get_image_dimensions(&bytes), Some((320, 180)));
    assert!(looks_like_image(&bytes));
}

#[test]
fn rejects_non_images_and_truncated_headers() {
    assert!(!looks_like_image(b"<html>not an image</html>"));
    assert_eq!(get_image_dimensions(b"\x89PNG\r\n"), None);
    assert_eq!(get_image_dimensions(b"GIF89a"), None);
    assert_eq!(get_image_dimensions(b"\xff\xd8\xff"), None);
}
