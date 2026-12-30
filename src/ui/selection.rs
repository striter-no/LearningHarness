//! Shared mouse-drag text selection for rendered markdown documents.

use gpui::{App, Bounds, ClipboardItem, FocusHandle, Pixels, Window};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone)]
struct ActiveSelection {
    doc_id: u64,
    anchor: usize,
    cursor: usize,
    dragging: bool,
}

impl ActiveSelection {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
}

#[derive(Default)]
pub struct SelectionState {
    active: RefCell<Option<ActiveSelection>>,
    bounds: RefCell<HashMap<u64, Bounds<Pixels>>>,
    docs: RefCell<HashMap<u64, String>>,
    focus: RefCell<Option<FocusHandle>>,
}

impl SelectionState {
    pub fn set_focus(&self, focus: FocusHandle) {
        *self.focus.borrow_mut() = Some(focus);
    }

    pub fn set_doc(&self, doc_id: u64, text: String) {
        let mut docs = self.docs.borrow_mut();
        if docs.len() > 256 && !docs.contains_key(&doc_id) {
            docs.clear();
        }
        docs.insert(doc_id, text);
    }

    pub fn record_bounds(&self, atom_id: u64, bounds: Bounds<Pixels>) {
        self.bounds.borrow_mut().insert(atom_id, bounds);
    }

    pub fn bounds(&self, atom_id: u64) -> Option<Bounds<Pixels>> {
        self.bounds.borrow().get(&atom_id).copied()
    }

    pub fn is_dragging(&self) -> bool {
        self.active.borrow().as_ref().is_some_and(|s| s.dragging)
    }

    pub fn begin(&self, doc_id: u64, offset: usize, window: &mut Window, cx: &mut App) {
        *self.active.borrow_mut() = Some(ActiveSelection { doc_id, anchor: offset, cursor: offset, dragging: true });
        if let Some(focus) = self.focus.borrow().clone() {
            window.focus(&focus, cx);
        }
        cx.refresh_windows();
    }

    pub fn update(&self, doc_id: u64, offset: usize, cx: &mut App) {
        let changed = {
            let mut active = self.active.borrow_mut();
            match active.as_mut() {
                Some(sel) if sel.dragging && sel.doc_id == doc_id && sel.cursor != offset => {
                    sel.cursor = offset;
                    true
                }
                _ => false,
            }
        };
        if changed {
            cx.refresh_windows();
        }
    }

    pub fn finish(&self, cx: &mut App) {
        let copy = {
            let mut active = self.active.borrow_mut();
            match active.as_mut() {
                Some(sel) if sel.dragging => {
                    sel.dragging = false;
                    let range = sel.range();
                    let doc_id = sel.doc_id;
                    if range.is_empty() {
                        None
                    } else {
                        Some((doc_id, range))
                    }
                }
                _ => None,
            }
        };
        if let Some((doc_id, range)) = copy {
            self.copy_range(doc_id, range, cx);
        }
        cx.refresh_windows();
    }

    pub fn copy_selected(&self, cx: &mut App) -> bool {
        let Some(sel) = self.active.borrow().clone() else { return false };
        let range = sel.range();
        if range.is_empty() {
            return false;
        }
        self.copy_range(sel.doc_id, range, cx);
        true
    }

    /// The currently selected text (if any), without touching the clipboard.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.active.borrow().clone()?;
        let range = sel.range();
        if range.is_empty() {
            return None;
        }
        let docs = self.docs.borrow();
        let doc = docs.get(&sel.doc_id)?;
        let start = floor_char_boundary(doc, range.start.min(doc.len()));
        let end = ceil_char_boundary(doc, range.end.min(doc.len())).max(start);
        let text = doc[start..end].trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    pub fn clear(&self, cx: &mut App) {
        if self.active.borrow_mut().take().is_some() {
            cx.refresh_windows();
        }
    }

    fn copy_range(&self, doc_id: u64, range: Range<usize>, cx: &mut App) {
        let text = {
            let docs = self.docs.borrow();
            let Some(doc) = docs.get(&doc_id) else { return };
            let start = floor_char_boundary(doc, range.start.min(doc.len()));
            let end = ceil_char_boundary(doc, range.end.min(doc.len())).max(start);
            doc[start..end].to_string()
        };
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Selection intersection with an atom's range, in atom-local bytes.
    pub fn local_range(&self, doc_id: u64, range: &Range<usize>) -> Option<Range<usize>> {
        let active = self.active.borrow();
        let sel = active.as_ref()?;
        if sel.doc_id != doc_id {
            return None;
        }
        let selected = sel.range();
        let start = selected.start.max(range.start);
        let end = selected.end.min(range.end);
        if start >= end {
            None
        } else {
            Some((start - range.start)..(end - range.start))
        }
    }
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}
