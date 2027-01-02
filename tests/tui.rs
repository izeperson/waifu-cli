use crossterm::event::{KeyCode, KeyModifiers};
use waifu::{is_ctrl_c, is_loading_cancel_key, tui_layout};

#[test]
fn image_and_prompt_layout_leaves_one_row_between_them() {
    let layout = tui_layout(24);

    assert_eq!(layout.image_top, 1);
    assert_eq!(layout.image_height, 21);
    assert_eq!(layout.prompt_row, 23);
    assert_eq!(layout.image_top + layout.image_height + 1, layout.prompt_row);
}

#[test]
fn loading_screen_cancel_keys_are_detected() {
    assert!(is_loading_cancel_key(KeyCode::Char('q'), KeyModifiers::empty()));
    assert!(is_loading_cancel_key(KeyCode::Esc, KeyModifiers::empty()));
    assert!(is_loading_cancel_key(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(!is_loading_cancel_key(KeyCode::Char('n'), KeyModifiers::empty()));
    assert!(!is_ctrl_c(KeyCode::Char('c'), KeyModifiers::empty()));
}
