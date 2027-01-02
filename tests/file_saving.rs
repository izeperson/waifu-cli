use std::time::{SystemTime, UNIX_EPOCH};
use waifu::save_bytes_unique_in;

#[test]
fn saves_to_new_names_without_overwriting_existing_files() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let directory = std::env::temp_dir().join(format!("waifu-cli-test-{}-{}", std::process::id(), nonce));
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("image.png"), b"keep this file").unwrap();

    let first = save_bytes_unique_in(&directory, "https://example.test/image.png?size=small", b"new image").unwrap();
    let second = save_bytes_unique_in(&directory, "https://example.test/image.png?size=large", b"another image").unwrap();

    assert_eq!(first, "image-1.png");
    assert_eq!(second, "image-2.png");
    assert_eq!(std::fs::read(directory.join("image.png")).unwrap(), b"keep this file");
    assert_eq!(std::fs::read(directory.join(&first)).unwrap(), b"new image");
    assert_eq!(std::fs::read(directory.join(&second)).unwrap(), b"another image");
    std::fs::remove_dir_all(directory).unwrap();
}
