use waifu::format_download_progress;

#[test]
fn formats_progress_as_a_percentage_when_content_length_is_known() {
    assert_eq!(format_download_progress(50, Some(100)), "Downloading image 50% (q to cancel)");
    assert_eq!(format_download_progress(150, Some(100)), "Downloading image 100% (q to cancel)");
}

#[test]
fn formats_downloaded_size_when_content_length_is_unknown() {
    assert_eq!(format_download_progress(1_048_576, None), "Downloading image (1.0 MiB, q to cancel)");
}
