//! Which theme the board takes, in a terminal that says what its background is, that
//! says so late, or that never does.

use std::thread::sleep;
use std::time::Duration;

use crate::screen::Screen;

const QUESTION: &str = "\x1b]11;?\x1b\\";
/// Taken for keys, it would open the editor with `e` and a form with `b`.
const DAY: &str = "\x1b]11;rgb:e1e1/e2e2/e7e7\x1b\\";
const NIGHT: &str = "\x1b]11;rgb:1a1a/1b1b/2626\x07";
/// Pasted, because the board draws what is typed one character at a time.
const WALRUS: &str = "\x1b[200~Walrus\x1b[201~";

/// The accents of the themes, as the terminal gets them.
const LIGHT_ACCENT: &str = "38;2;29;74;158";
const DARK_ACCENT: &str = "38;2;122;162;247";

/// Try again if the answer did not count. The board waits for it only for a moment, which
/// can be over on a busy machine before the test gets to answer.
fn answer_in_time(attempt: impl Fn() -> Result<(), String>) {
    let mut problem = String::new();
    for _ in 0..20 {
        match attempt() {
            Ok(()) => return,
            Err(it) => problem = it,
        }
    }
    panic!("{problem}");
}

#[test]
fn the_default_theme_suits_the_background_of_the_terminal() {
    for (answer, accent, other) in [
        (DAY, LIGHT_ACCENT, DARK_ACCENT),
        (NIGHT, DARK_ACCENT, LIGHT_ACCENT),
    ] {
        answer_in_time(|| {
            let mut screen = Screen::open("");
            screen.wait_for(QUESTION);
            // The user types while the terminal answers.
            screen.send(&format!("n{answer}{WALRUS}"));
            screen.wait_for("Walrus");
            screen.send("\x03");
            let output = screen.wait_for_the_end();
            let fits = output.contains(accent) && !output.contains(other);
            fits.then_some(()).ok_or(format!("{output:?}"))
        });
    }
}

#[test]
fn a_late_answer_is_neither_a_colour_nor_a_key() {
    let mut screen = Screen::open("");
    // The board has given up waiting, and shows itself.
    screen.wait_for("S-1");
    screen.send(DAY);
    screen.send(&format!("n{WALRUS}"));
    screen.wait_for("Walrus");
    screen.send("\x03");
    let output = screen.wait_for_the_end();
    assert!(output.contains(DARK_ACCENT), "{output:?}");
    assert!(!output.contains(LIGHT_ACCENT), "{output:?}");
    assert!(!output.contains("rgb"), "{output:?}");
    assert!(!screen.edited.exists(), "the editor was opened");
}

#[test]
fn an_answer_after_quitting_is_not_left_to_the_shell() {
    answer_in_time(|| {
        let mut screen = Screen::open("");
        screen.wait_for("S-1");
        screen.send("\x03");
        sleep(Duration::from_millis(100));
        screen.send(DAY);
        screen.wait_for_the_end();
        match screen.left_to_read() {
            0 => Ok(()),
            left => Err(format!("{left} bytes are left")),
        }
    });
}

#[test]
fn a_fixed_theme_does_not_ask_the_terminal() {
    for (name, accent) in [
        ("dark", Some(DARK_ACCENT)),
        ("light", Some(LIGHT_ACCENT)),
        ("mono", None),
    ] {
        let mut screen = Screen::open(&format!("[ui]\ntheme = \"{name}\"\n"));
        screen.wait_for("S-1");
        screen.send("\x03");
        let output = screen.wait_for_the_end();
        assert!(!output.contains(QUESTION), "{name}: {output:?}");
        for other in [LIGHT_ACCENT, DARK_ACCENT] {
            let expected = accent == Some(other);
            assert_eq!(output.contains(other), expected, "{name}: {output:?}");
        }
    }
}
