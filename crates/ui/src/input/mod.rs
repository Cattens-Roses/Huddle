use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui::actions;
use gpui::{
    App, Bounds, ClipboardEntry, ClipboardItem, Context, EntityInputHandler, FocusHandle,
    Focusable, Image, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ShapedLine, SharedString, UTF16Selection, Window, WrappedLine, point, px, size,
};

/// An image taken from the clipboard, either the bitmap itself or a copied file.
#[derive(Clone)]
pub enum PastedPicture {
    Image(Image),
    File(std::path::PathBuf),
}
use unicode_segmentation::UnicodeSegmentation;

mod element;
mod proofreading;
mod typing;

actions!(
    input,
    [
        Backspace,
        BackspaceWord,
        BackspaceToStart,
        Delete,
        DeleteWord,
        DeleteToEnd,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Dismiss,
        Cut,
        Copy,
        Space,
        Newline,
        Up,
        Down,
        SelectUp,
        SelectDown,
        ShowCharacterPalette
    ]
);

pub const INPUT_CONTEXT: &str = "Input";

const CARET: Pixels = px(2.);
const CARET_LINES: f32 = 1.25;
/// How many lines a growing field shows before it scrolls.
pub(crate) const GROWING_ROWS: usize = 8;

type Motion = fn(&str, usize) -> usize;

fn clamp_offset(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn clamp_range(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = clamp_offset(text, range.start);
    start..clamp_offset(text, range.end).max(start)
}

const MASK: &str = "•";

fn mask_map(content: &str) -> Vec<usize> {
    let mut map = vec![0usize; content.len() + 1];
    let mut display = 0usize;
    for (start, grapheme) in content.grapheme_indices(true) {
        map[start..start + grapheme.len()].fill(display);
        display += MASK.len();
    }
    map[content.len()] = display;
    map
}

pub(crate) fn masked_text(content: &str) -> (SharedString, Vec<usize>) {
    let mut text = String::with_capacity(content.len());
    for _ in content.graphemes(true) {
        text.push_str(MASK);
    }
    (text.into(), mask_map(content))
}

fn content_at(content: &str, display: usize) -> usize {
    let map = mask_map(content);
    let at = map.partition_point(|&offset| offset < display);
    at.min(content.len())
}

fn previous_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_offset(text, offset);
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .rev()
        .find(|&index| index < offset)
        .unwrap_or(0)
}

fn next_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_offset(text, offset);
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .find(|&index| index > offset)
        .unwrap_or(text.len())
}

fn previous_word(text: &str, offset: usize) -> usize {
    let head = text[..clamp_offset(text, offset)].trim_end();
    head.char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace())
        .map(|(index, character)| index + character.len_utf8())
        .unwrap_or(0)
}

fn next_word(text: &str, offset: usize) -> usize {
    let offset = clamp_offset(text, offset);
    let tail = &text[offset..];
    let skipped = tail.len() - tail.trim_start().len();
    let word = &tail[skipped..];
    let end = word
        .char_indices()
        .find(|(_, character)| character.is_whitespace())
        .map(|(index, _)| index)
        .unwrap_or(word.len());
    offset + skipped + end
}

fn word_at(text: &str, offset: usize) -> Range<usize> {
    let offset = clamp_offset(text, offset);
    let after = text[offset..].chars().next();
    let before = text[..offset].chars().next_back();
    let Some(anchor) = after
        .filter(|character| !character.is_whitespace())
        .or(before)
        .or(after)
    else {
        return offset..offset;
    };

    let space = anchor.is_whitespace();
    let start = text[..offset]
        .char_indices()
        .rev()
        .find(|(_, character)| character.is_whitespace() != space)
        .map(|(index, character)| index + character.len_utf8())
        .unwrap_or(0);
    let end = text[offset..]
        .char_indices()
        .find(|(_, character)| character.is_whitespace() != space)
        .map(|(index, _)| offset + index)
        .unwrap_or(text.len());
    start..end
}

fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf8 = 0;
    let mut utf16 = 0;
    for character in text.chars() {
        if utf16 >= offset {
            break;
        }
        utf16 += character.len_utf16();
        utf8 += character.len_utf8();
    }
    utf8
}

fn offset_to_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    let mut utf8 = 0;
    for character in text.chars() {
        if utf8 >= offset {
            break;
        }
        utf8 += character.len_utf8();
        utf16 += character.len_utf16();
    }
    utf16
}

pub struct Input {
    spell_check: bool,
    spelling: Vec<proofreading::Issue>,
    spelling_available: Option<bool>,
    spelling_target: Option<usize>,
    spelling_revision: u64,
    spell_task: Option<gpui::Task<()>>,
    typing: typing::Typing,
    focus_handle: FocusHandle,
    hint: SharedString,
    icon: Option<SharedString>,
    compact: bool,
    tucked: bool,
    blurred: bool,
    clearable: bool,
    masked: bool,
    growing: bool,
    rows: usize,
    scroll: usize,
    line_height: Pixels,
    preferred_x: Option<Pixels>,
    last_lines: Vec<WrappedLine>,
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    selecting: bool,
    selected_word: Option<Range<usize>>,
    context_menu: Option<Point<Pixels>>,
    paste_image: Option<Rc<dyn Fn(PastedPicture, &mut Window, &mut App)>>,
    activity: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
    edit: Option<Rc<dyn Fn(&str, &mut App)>>,
}

impl Input {
    pub fn new(hint: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            typing: typing::Typing::default(),
            spell_check: false,
            spelling: Vec::new(),
            spelling_available: None,
            spelling_target: None,
            spelling_revision: 0,
            spell_task: None,
            focus_handle: cx.focus_handle(),
            hint: hint.into(),
            icon: None,
            compact: false,
            tucked: false,
            blurred: false,
            clearable: false,
            masked: false,
            growing: false,
            rows: 1,
            scroll: 0,
            line_height: px(0.),
            preferred_x: None,
            last_lines: Vec::new(),
            content: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            selecting: false,
            selected_word: None,
            context_menu: None,
            paste_image: None,
            activity: None,
            edit: None,
        }
    }

    pub fn icon(mut self, path: impl Into<SharedString>) -> Self {
        self.icon = Some(path.into());
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn tucked(mut self) -> Self {
        self.tucked = true;
        self
    }

    /// Marks a field that floats over content, the settings header say. It always casts a
    /// soft shadow, and draws as frosted glass rather than the flat secondary fill while
    /// `blurring` is on. The flag is usually set once at construction, so the field asks
    /// `blurring` itself at render.
    pub fn blurred(mut self) -> Self {
        self.blurred = true;
        self
    }

    pub fn clearable(mut self) -> Self {
        self.clearable = true;
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Lets the field wrap and grow with its text, up to a few lines, then scroll.
    /// Shift+Enter inserts a line break. Enter still submits.
    pub fn growing(mut self) -> Self {
        self.growing = true;
        self
    }

    /// Smooth ink and caret feedback for direct typing in a composer.
    pub fn animated_typing(mut self) -> Self {
        self.typing.enabled = true;
        self
    }

    /// Local spelling checks and correction suggestions in the context menu.
    pub fn proofreading(mut self) -> Self {
        self.spell_check = true;
        self
    }

    fn schedule_proofreading(&mut self, cx: &mut Context<Self>) {
        self.spelling_revision = self.spelling_revision.wrapping_add(1);
        self.spell_task = None;
        self.spelling.clear();
        self.spelling_available = None;
        if !self.spell_check
            || self.masked
            || self.marked_range.is_some()
            || self.content.is_empty()
            || self.content.len() > 16000
        {
            return;
        }
        let revision = self.spelling_revision;
        let text = self.content.clone();
        self.spell_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(400))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move { proofreading::check(&text) })
                .await;
            this.update(cx, |input, cx| {
                if input.spelling_revision == revision {
                    input.spelling = result.issues;
                    input.spelling_available = Some(result.available);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn correct_spelling(
        &mut self,
        issue: &proofreading::Issue,
        suggestion: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.masked || self.content.get(issue.range.clone()) != Some(issue.word.as_str()) {
            return false;
        }
        let range = self.range_to_utf16(&issue.range);
        self.replace_text_in_range(Some(range), suggestion, window, cx);
        true
    }

    /// Receives an image pasted into a growing field. Text pastes are unchanged.
    pub fn on_paste_image(
        &mut self,
        listener: impl Fn(PastedPicture, &mut Window, &mut App) + 'static,
    ) {
        self.paste_image = Some(Rc::new(listener));
    }

    pub fn pastes_images(&self) -> bool {
        self.paste_image.is_some()
    }

    /// Fires when the field is clicked or its text changes, so a selection elsewhere can step aside.
    pub fn on_activity(&mut self, listener: impl Fn(&mut Window, &mut App) + 'static) {
        self.activity = Some(Rc::new(listener));
    }

    /// Fires for user text edits, including paste and IME composition, but not selection or set_text.
    pub fn on_edit(&mut self, listener: impl Fn(&str, &mut App) + 'static) {
        self.edit = Some(Rc::new(listener));
    }

    pub fn has_selection(&self) -> bool {
        !clamp_range(&self.content, &self.selected_range).is_empty()
    }

    /// Drops the highlight and leaves the caret where it is.
    pub fn collapse(&mut self, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            return;
        }
        let cursor = self.cursor();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        cx.notify();
    }

    fn activity(&self, window: &mut Window, cx: &mut App) {
        if let Some(listener) = self.activity.clone() {
            listener(window, cx);
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    /// Selection in UTF-8 bytes, for composer completions.
    pub fn selection(&self) -> Range<usize> {
        clamp_range(&self.content, &self.selected_range)
    }

    /// Replaces a completion range and keeps the caret immediately after it.
    pub fn insert_completion(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        let range = clamp_range(&self.content, &range);
        self.splice(&range, text);
        let caret = range.start + text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_x = None;
        self.note_growth();
        self.schedule_proofreading(cx);
        cx.notify();
    }

    pub fn set_hint(&mut self, hint: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.hint = hint.into();
        cx.notify();
    }

    /// Draws the content as dots, or stops. Offsets stay content offsets either way, so the
    /// caret and the selection survive the flip.
    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.masked = masked;
        self.schedule_proofreading(cx);
        cx.notify();
    }

    fn placeholder(&self) -> SharedString {
        match self.hint.is_empty() {
            true => SharedString::default(),
            false => i18n::lookup(&self.hint, None),
        }
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.typing.reset();
        self.content = text.into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_x = None;
        self.scroll = 0;
        if self.growing {
            self.rows = self.content.split('\n').count().max(1);
        }
        self.schedule_proofreading(cx);
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text("", cx);
        if let Some(edit) = self.edit.clone() {
            edit(&self.content, cx);
        }
        self.focus(window, cx);
    }

    fn cursor(&self) -> usize {
        match self.selection_reversed {
            true => self.selected_range.start,
            false => self.selected_range.end,
        }
    }

    fn step(&mut self, motion: Motion, backward: bool, cx: &mut Context<Self>) {
        let offset = match (self.selected_range.is_empty(), backward) {
            (true, _) => motion(&self.content, self.cursor()),
            (false, true) => self.selected_range.start,
            (false, false) => self.selected_range.end,
        };
        self.move_to(offset, cx);
    }

    fn extend(&mut self, motion: Motion, cx: &mut Context<Self>) {
        self.select_to(motion(&self.content, self.cursor()), cx);
    }

    fn erase(&mut self, motion: Motion, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.extend(motion, cx);
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = previous_boundary(&self.content, self.cursor());
            if prev == self.cursor() {
                window.play_system_bell();
                return;
            }
            self.move_to(prev, cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = next_boundary(&self.content, self.cursor());
            if next == self.cursor() {
                window.play_system_bell();
                return;
            }
            self.move_to(next, cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(previous_word, true, cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(next_word, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.extend(previous_boundary, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.extend(next_boundary, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.extend(previous_word, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.extend(next_word, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self
            .row_bounds(self.cursor())
            .map(|(start, _)| start)
            .unwrap_or(0);
        self.move_to(offset, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self
            .row_bounds(self.cursor())
            .map(|(_, end)| end)
            .unwrap_or(self.content.len());
        self.move_to(offset, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self
            .row_bounds(self.cursor())
            .map(|(start, _)| start)
            .unwrap_or(0);
        self.select_to(offset, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self
            .row_bounds(self.cursor())
            .map(|(_, end)| end)
            .unwrap_or(self.content.len());
        self.select_to(offset, cx);
    }

    fn space(&mut self, _: &Space, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_text_in_range(None, " ", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = previous_boundary(&self.content, self.cursor());
            if prev == self.cursor() {
                window.play_system_bell();
                return;
            }
        }
        self.erase(previous_boundary, window, cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = next_boundary(&self.content, self.cursor());
            if next == self.cursor() {
                window.play_system_bell();
                return;
            }
        }
        self.erase(next_boundary, window, cx);
    }

    fn backspace_word(&mut self, _: &BackspaceWord, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(previous_word, window, cx);
    }

    fn delete_word(&mut self, _: &DeleteWord, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(next_word, window, cx);
    }

    /// Erases from the caret back to the start of the field (`cmd-backspace` on macOS).
    fn backspace_to_start(
        &mut self,
        _: &BackspaceToStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.erase(|_, _| 0, window, cx);
    }

    /// Erases from the caret to the end of the field (`cmd-delete` and `ctrl-k` on macOS).
    fn delete_to_end(&mut self, _: &DeleteToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.erase(|text, _| text.len(), window, cx);
    }

    fn write_selection(&self, cx: &mut Context<Self>) -> bool {
        let range = clamp_range(&self.content, &self.selected_range);
        if range.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_owned()));
        true
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.write_selection(cx) {
            cx.propagate();
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.write_selection(cx) {
            self.replace_text_in_range(None, "", window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if self.growing
            && let Some(listener) = self.paste_image.clone()
            && let Some(picture) = pasted_picture(&item)
        {
            listener(picture, window, cx);
            return;
        }
        let Some(pasted) = item.text() else {
            return;
        };
        let text = match self.growing {
            true => pasted.replace("\r\n", "\n").replace('\r', "\n"),
            false => pasted.replace(['\n', '\r'], " "),
        };
        self.replace_text_in_range(None, &text, window, cx);
    }

    fn newline(&mut self, _: &Newline, window: &mut Window, cx: &mut Context<Self>) {
        if self.growing {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(true, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(true, true, cx);
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn select_word(&mut self, offset: usize, cx: &mut Context<Self>) {
        let word = word_at(&self.content, offset);
        self.selected_word = Some(word.clone());
        self.move_to(word.start, cx);
        self.select_to(word.end, cx);
    }

    fn select_words(&mut self, anchor: Range<usize>, offset: usize, cx: &mut Context<Self>) {
        let hovered = word_at(&self.content, offset);
        self.selected_range = hovered.start.min(anchor.start)..hovered.end.max(anchor.end);
        self.selection_reversed = offset < anchor.start;
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        self.focus(window, cx);
        self.activity(window, cx);
        if event.button == MouseButton::Right {
            self.spelling_target = Some(self.offset_for(event.position));
            self.context_menu = Some(event.position);
            window.prevent_default();
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.selecting = true;
        let offset = self.offset_for(event.position);
        match (event.click_count, event.modifiers.shift) {
            (0 | 1, true) => {
                self.selected_word = None;
                self.select_to(offset, cx);
            }
            (0 | 1, false) => {
                self.selected_word = None;
                self.move_to(offset, cx);
            }
            (2, _) => self.select_word(offset, cx),
            _ => {
                self.selected_word = None;
                self.select_all(&SelectAll, window, cx);
            }
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        let offset = self.offset_for(event.position);
        match self.selected_word.clone() {
            Some(anchor) => self.select_words(anchor, offset, cx),
            None => self.select_to(offset, cx),
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
        self.selected_word = None;
    }

    fn offset_for(&self, position: Point<Pixels>) -> usize {
        if self.growing {
            let Some(bounds) = self.last_bounds else {
                return 0;
            };
            let y = position.y - bounds.top() + self.line_height * self.scroll as f32;
            return self.offset_at(point(position.x - bounds.left(), y));
        }
        let Some((bounds, line)) = self.last_bounds.as_ref().zip(self.last_layout.as_ref()) else {
            return 0;
        };
        if position.x < bounds.left() {
            return 0;
        }
        let offset = line.closest_index_for_x(position.x - bounds.left());
        match self.masked && !self.content.is_empty() {
            true => content_at(&self.content, offset),
            false => clamp_offset(&self.content, offset),
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.typing.reset();
        let offset = clamp_offset(&self.content, offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.preferred_x = None;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.typing.reset();
        let offset = clamp_offset(&self.content, offset);
        self.preferred_x = None;
        match self.selection_reversed {
            true => self.selected_range.start = offset,
            false => self.selected_range.end = offset,
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        cx.notify();
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let range = clamp_range(&self.content, range);
        offset_to_utf16(&self.content, range.start)..offset_to_utf16(&self.content, range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = offset_from_utf16(&self.content, range.start);
        start..offset_from_utf16(&self.content, range.end).max(start)
    }

    fn edited_range(&self, range_utf16: Option<&Range<usize>>) -> Range<usize> {
        let range = range_utf16
            .map(|range| self.range_from_utf16(range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        clamp_range(&self.content, &range)
    }

    fn splice(&mut self, range: &Range<usize>, text: &str) {
        self.spelling_revision = self.spelling_revision.wrapping_add(1);
        self.spelling.clear();
        self.spell_task = None;
        if self.typing.enabled
            && !self.masked
            && self.marked_range.is_none()
            && self.selected_range.is_empty()
            && range.len() <= 4
            && !text.contains('\n')
            && text.graphemes(true).count() <= 1
        {
            self.typing.edit(
                range.start..range.start + text.len(),
                std::time::Instant::now(),
            );
        } else {
            self.typing.reset();
        }
        self.content =
            (self.content[..range.start].to_owned() + text + &self.content[range.end..]).into();
    }

    fn note_growth(&mut self) {
        if !self.growing {
            return;
        }
        let hard = self.content.split('\n').count().max(1);
        if hard > self.rows {
            self.rows = hard;
        }
    }

    /// One paragraph of the last wrapped layout, in content coordinates.
    fn paragraphs(&self) -> Vec<(usize, usize, Pixels, Pixels)> {
        let mut paragraphs = Vec::new();
        let mut at = 0usize;
        let mut top = px(0.);
        for line in &self.last_lines {
            let len = line.len();
            let height = self.line_height * (line.wrap_boundaries.len() + 1) as f32;
            paragraphs.push((at, len, top, height));
            at += len;
            if self.content[at..].starts_with('\n') {
                at += 1;
            }
            top += height;
        }
        paragraphs
    }

    fn locate(&self, offset: usize) -> Option<Point<Pixels>> {
        let paragraphs = self.paragraphs();
        if paragraphs.is_empty() {
            return Some(point(px(0.), px(0.)));
        }
        for (index, (start, len, top, _)) in paragraphs.iter().copied().enumerate() {
            let last = index + 1 == paragraphs.len();
            if offset <= start + len || last {
                let local = offset.saturating_sub(start).min(len);
                let pos = self.last_lines[index]
                    .position_for_index(local, self.line_height)
                    .unwrap_or(point(px(0.), px(0.)));
                return Some(point(pos.x, top + pos.y));
            }
        }
        None
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let paragraphs = self.paragraphs();
        let Some((index, (start, len, top, height))) = paragraphs
            .iter()
            .copied()
            .enumerate()
            .find(|(_, (_, _, top, height))| position.y < *top + *height)
            .or_else(|| {
                paragraphs
                    .last()
                    .copied()
                    .map(|para| (paragraphs.len() - 1, para))
            })
        else {
            return 0;
        };
        let local_y = (position.y - top).clamp(px(0.), (height - px(1.)).max(px(0.)));
        let local = match self.last_lines[index]
            .closest_index_for_position(point(position.x.max(px(0.)), local_y), self.line_height)
        {
            Ok(index) | Err(index) => index,
        };
        start + local.min(len)
    }

    /// The content range of the visual row the caret is on.
    fn row_bounds(&self, offset: usize) -> Option<(usize, usize)> {
        if self.line_height == px(0.) || self.last_lines.is_empty() {
            return None;
        }
        let point = self.locate(offset)?;
        let row = (point.y / self.line_height) as usize;
        let mut at = 0usize;
        let mut seen = 0usize;
        for line in &self.last_lines {
            let len = line.len();
            let mut local_start = 0usize;
            let mut breaks = line
                .wrap_boundaries
                .iter()
                .map(|boundary| {
                    line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index
                })
                .collect::<Vec<_>>();
            breaks.push(len);
            for local_end in breaks {
                if seen == row {
                    return Some((at + local_start, at + local_end));
                }
                seen += 1;
                local_start = local_end;
            }
            at += len;
            if self.content[at..].starts_with('\n') {
                at += 1;
            }
        }
        None
    }

    fn vertical(&mut self, down: bool, selecting: bool, cx: &mut Context<Self>) {
        if !self.growing || self.line_height == px(0.) || self.last_lines.is_empty() {
            return;
        }
        let Some(origin) = self.locate(self.cursor()) else {
            return;
        };
        let x = self.preferred_x.unwrap_or(origin.x);
        let y = match down {
            true => origin.y + self.line_height * 1.5,
            false => origin.y - self.line_height * 0.5,
        };
        let offset = match y < px(0.) {
            true => 0,
            false => self.offset_at(point(x, y)),
        };
        match selecting {
            true => self.select_to(offset, cx),
            false => self.move_to(offset, cx),
        }
        self.preferred_x = Some(x);
    }
}

impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
        actual.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.edited_range(range_utf16.as_ref());
        self.splice(&range, text);
        if let Some(edit) = self.edit.clone() {
            edit(&self.content, cx);
        }
        self.activity(window, cx);

        let caret = range.start + text.len();
        self.selected_range = caret..caret;
        self.selection_reversed = false;
        self.marked_range.take();
        self.preferred_x = None;
        self.note_growth();
        self.schedule_proofreading(cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.edited_range(range_utf16.as_ref());
        self.splice(&range, text);
        self.typing.reset();
        if let Some(edit) = self.edit.clone() {
            edit(&self.content, cx);
        }
        self.activity(window, cx);

        let caret = range.start + text.len();
        self.marked_range = (!text.is_empty()).then_some(range.start..caret);
        let selected = selected
            .map(|utf16| {
                range.start + offset_from_utf16(text, utf16.start)
                    ..range.start + offset_from_utf16(text, utf16.end)
            })
            .unwrap_or(caret..caret);
        self.selected_range = clamp_range(&self.content, &selected);
        self.selection_reversed = false;
        self.preferred_x = None;
        self.note_growth();
        self.schedule_proofreading(cx);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.growing {
            let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
            let origin = self.locate(range.start)?;
            let y = origin.y - self.line_height * self.scroll as f32;
            return Some(Bounds::new(
                point(bounds.left() + origin.x, bounds.top() + y),
                size(px(1.), self.line_height),
            ));
        }
        let line = self.last_layout.as_ref()?;
        let range = clamp_range(&self.content, &self.range_from_utf16(&range_utf16));
        let at = |offset: usize| match self.masked && !self.content.is_empty() {
            true => mask_map(&self.content)[offset],
            false => offset,
        };
        Some(Bounds::from_corners(
            point(
                bounds.left() + line.x_for_index(at(range.start)),
                bounds.top(),
            ),
            point(
                bounds.left() + line.x_for_index(at(range.end)),
                bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        if self.growing {
            let index = self.offset_for(position);
            return Some(offset_to_utf16(&self.content, index));
        }
        let bounds = self.last_bounds?;
        let line = self.last_layout.as_ref()?;
        let index = line.index_for_x(position.x - bounds.left())?;
        let index = match self.masked && !self.content.is_empty() {
            true => content_at(&self.content, index),
            false => clamp_offset(&self.content, index),
        };
        Some(offset_to_utf16(&self.content, index))
    }
}

fn pasted_picture(item: &ClipboardItem) -> Option<PastedPicture> {
    for entry in item.entries() {
        if let ClipboardEntry::Image(image) = entry {
            return Some(PastedPicture::Image(image.clone()));
        }
    }
    for entry in item.entries() {
        if let ClipboardEntry::ExternalPaths(paths) = entry
            && let Some(path) = paths.paths().iter().find(|path| is_image_path(path))
        {
            return Some(PastedPicture::File(path.clone()));
        }
    }
    None
}

fn is_image_path(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTI: &str = "héllo wörld";

    #[test]
    fn clamps_past_the_end() {
        assert_eq!(clamp_offset("", 25), 0);
        assert_eq!(clamp_offset("abc", 25), 3);
        assert_eq!(clamp_offset("abc", 2), 2);
    }

    #[test]
    fn clamps_to_char_boundaries() {
        assert_eq!(clamp_offset(MULTI, 2), 1);
        assert_eq!(clamp_offset(MULTI, 3), 3);
        assert_eq!(clamp_offset("😀", 1), 0);
        assert_eq!(clamp_offset("😀", 3), 0);
        assert_eq!(clamp_offset("😀", 4), 4);
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn clamps_ranges_in_order() {
        assert_eq!(clamp_range("abc", &(9..12)), 3..3);
        assert_eq!(clamp_range("abc", &(2..1)), 2..2);
        assert_eq!(clamp_range(MULTI, &(2..7)), 1..7);
        assert_eq!(clamp_range("", &(4..25)), 0..0);
    }

    #[test]
    fn walks_char_boundaries() {
        assert_eq!(previous_boundary("", 25), 0);
        assert_eq!(next_boundary("", 25), 0);
        assert_eq!(previous_boundary(MULTI, 3), 1);
        assert_eq!(next_boundary(MULTI, 1), 3);
        assert_eq!(next_boundary("abc", 99), 3);
        assert_eq!(previous_boundary("abc", 99), 2);
    }

    #[test]
    fn walks_words_backwards() {
        assert_eq!(previous_word("", 25), 0);
        assert_eq!(previous_word("hello world", 11), 6);
        assert_eq!(previous_word("hello world", 6), 0);
        assert_eq!(previous_word("hello world   ", 14), 6);
        assert_eq!(previous_word("  ", 2), 0);
        assert_eq!(previous_word(MULTI, 13), 7);
    }

    #[test]
    fn walks_words_forwards() {
        assert_eq!(next_word("", 25), 0);
        assert_eq!(next_word("hello world", 0), 5);
        assert_eq!(next_word("hello world", 5), 11);
        assert_eq!(next_word("hello   world", 5), 13);
        assert_eq!(next_word("hello world", 99), 11);
        assert_eq!(next_word(MULTI, 0), 6);
    }

    #[test]
    fn converts_utf16_offsets() {
        assert_eq!(offset_from_utf16("😀a", 2), 4);
        assert_eq!(offset_from_utf16("😀a", 99), 5);
        assert_eq!(offset_to_utf16("😀a", 4), 2);
        assert_eq!(offset_to_utf16("😀a", 99), 3);
        assert_eq!(offset_from_utf16("", 25), 0);
        assert_eq!(offset_to_utf16("", 25), 0);
    }
}
