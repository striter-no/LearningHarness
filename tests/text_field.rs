//! Widget-level tests for TextField: typing, hotkeys, masking and change callbacks.

use gpui::{AnyWindowHandle, AppContext, Context, Entity, Focusable, ParentElement, Styled, TestAppContext, Window, px};
use learningharness::ui::widgets::TextField;

struct Harness {
    field: Entity<TextField>,
    focus: gpui::FocusHandle,
}

impl gpui::Render for Harness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let theme = learningharness::ui::theme::Theme::light();
        cx.set_global(learningharness::ui::ThemeGlobal(theme));
        gpui::div().size_full().child(self.field.clone())
    }
}

struct Fixture {
    view: Entity<Harness>,
    window: AnyWindowHandle,
    changed: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl Fixture {
    fn text(&self, cx: &mut TestAppContext) -> String {
        let view = self.view.clone();
        cx.update(|app| view.read(app).field.read(app).text.clone())
    }
}

fn setup(cx: &mut TestAppContext, masked: bool) -> Fixture {
    let changed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let changed_for_field = changed.clone();
    let (view, cx) = cx.add_window_view(|_window, cx| {
        let changed_c = changed_for_field.clone();
        let field = cx.new(|cx| {
            let mut f = TextField::new(cx, "placeholder");
            f.masked = masked;
            f.font_size = px(14.);
            f.on_change = Some(Box::new(move |text: &str, _, _| {
                changed_c.borrow_mut().push(text.to_string());
            }));
            f
        });
        let focus = field.read(cx).focus_handle(cx);
        Harness { field, focus }
    });
    cx.run_until_parked();
    let window = cx.update(|window, _| window.window_handle());
    let focus = cx.update(|_, app| view.read(app).focus.clone());
    cx.update_window(window, |_, window, cx| window.focus(&focus, cx)).unwrap();
    cx.run_until_parked();
    Fixture { view, window, changed }
}

#[gpui::test]
fn typing_fires_on_change(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "hello");
    assert_eq!(f.text(cx), "hello");
    assert_eq!(*f.changed.borrow(), vec!["h", "he", "hel", "hell", "hello"]);
}

#[gpui::test]
fn ctrl_backspace_deletes_word(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "hi world");
    assert_eq!(f.text(cx), "hi world");
    cx.simulate_keystrokes(f.window, "ctrl-backspace");
    assert_eq!(f.text(cx), "hi ");
    cx.simulate_keystrokes(f.window, "ctrl-backspace");
    assert_eq!(f.text(cx), "");
}

#[gpui::test]
fn masked_field_accepts_and_deletes_word_wise(cx: &mut TestAppContext) {
    let f = setup(cx, true);
    cx.simulate_input(f.window, "sk-abc");
    assert_eq!(f.text(cx), "sk-abc");
    cx.simulate_keystrokes(f.window, "ctrl-backspace");
    assert_eq!(f.text(cx), "sk-");
}

#[gpui::test]
fn home_end_move_the_caret(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "abc");
    cx.simulate_keystrokes(f.window, "home");
    cx.simulate_input(f.window, "x");
    assert_eq!(f.text(cx), "xabc");
    cx.simulate_keystrokes(f.window, "end");
    // Nothing after the caret: ctrl-delete deletes nothing.
    cx.simulate_keystrokes(f.window, "ctrl-delete");
    assert_eq!(f.text(cx), "xabc");
    cx.simulate_keystrokes(f.window, "home");
    // Ctrl+Delete at the start removes the whole word "xabc".
    cx.simulate_keystrokes(f.window, "ctrl-delete");
    assert_eq!(f.text(cx), "");
}

#[gpui::test]
fn select_all_copy_and_replace(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "hello");
    cx.simulate_keystrokes(f.window, "ctrl-a");
    cx.simulate_keystrokes(f.window, "ctrl-c");
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("hello".to_string()));
    cx.simulate_input(f.window, "x");
    assert_eq!(f.text(cx), "x");
}

#[gpui::test]
fn shift_selection_copies_and_deletes(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "abc");
    cx.simulate_keystrokes(f.window, "shift-left");
    cx.simulate_keystrokes(f.window, "shift-left");
    cx.simulate_keystrokes(f.window, "ctrl-c");
    assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some("bc".to_string()));
    cx.simulate_keystrokes(f.window, "backspace");
    assert_eq!(f.text(cx), "a");
}

#[gpui::test]
fn ctrl_arrow_jumps_by_words(cx: &mut TestAppContext) {
    let f = setup(cx, false);
    cx.simulate_input(f.window, "one two");
    cx.simulate_keystrokes(f.window, "ctrl-left");
    // The caret sits before "two"; backspace removes the separator.
    cx.simulate_keystrokes(f.window, "backspace");
    assert_eq!(f.text(cx), "onetwo");
    cx.simulate_keystrokes(f.window, "ctrl-left");
    // A single-line field ignores newline insertion.
    cx.simulate_keystrokes(f.window, "shift-enter");
    assert_eq!(f.text(cx), "onetwo");
}
