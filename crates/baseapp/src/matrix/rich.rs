use std::ops::Range;
use std::rc::Rc;

use super::text_selection::Selection;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, ElementId, FontStyle, FontWeight,
    GlobalElementId, HighlightStyle, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, SharedString, StrikethroughStyle,
    StyledText, TextLayout, UnderlineStyle, Window, div, px,
};
use ruma::html::{Html, NodeData, NodeRef};
use ui::{ActiveTheme as _, Text};

const MONO: &str = if cfg!(target_os = "windows") {
    "Consolas"
} else if cfg!(target_os = "macos") {
    "Menlo"
} else {
    "DejaVu Sans Mono"
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Marks {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    spoiler: bool,
}

#[derive(Clone)]
struct Segment {
    range: Range<usize>,
    marks: Marks,
    link: Option<usize>,
}

/// How a block of text sits in its row.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Default)]
pub struct Line {
    text: String,
    segments: Vec<Segment>,
    links: Vec<String>,
    align: Align,
    /// 1 to 6 for a heading, 0 for anything else.
    level: u8,
}

#[derive(Clone)]
pub enum Block {
    Text(Line),
    Heading(Line),
    Quote(Vec<Block>),
    Code(String),
    Item {
        depth: usize,
        bullet: String,
        line: Line,
    },
    Rule,
    /// Rows of cells; the first `header` rows are column headings.
    Table {
        header: usize,
        rows: Vec<Vec<Line>>,
    },
}

pub type Rich = Vec<Block>;

impl Line {
    fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    fn push(&mut self, text: &str, marks: Marks, link: Option<&str>) {
        if text.is_empty() {
            return;
        }
        match link {
            Some(link) => {
                let index = self.links.len();
                self.links.push(link.to_owned());
                self.segment(text, marks, Some(index));
            }
            None if marks.code => self.segment(text, marks, None),
            None => {
                let mut at = 0;
                for found in links(text) {
                    self.segment(&text[at..found.start], marks, None);
                    let index = self.links.len();
                    self.links.push(text[found.clone()].to_owned());
                    self.segment(&text[found.clone()], marks, Some(index));
                    at = found.end;
                }
                self.segment(&text[at..], marks, None);
            }
        }
    }

    fn segment(&mut self, text: &str, marks: Marks, link: Option<usize>) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        self.segments.push(Segment {
            range: start..self.text.len(),
            marks,
            link,
        });
    }

    /// Adds another line after this one, on a new row.
    fn append(&mut self, other: &Line) {
        if !self.text.is_empty() {
            self.segment("\n", Marks::default(), None);
        }
        let shift = self.text.len();
        let links = self.links.len();
        self.text.push_str(&other.text);
        self.links.extend(other.links.iter().cloned());
        self.segments
            .extend(other.segments.iter().map(|segment| Segment {
                range: segment.range.start + shift..segment.range.end + shift,
                marks: segment.marks,
                link: segment.link.map(|link| link + links),
            }));
    }

    fn trim_end(&mut self) {
        let len = self.text.trim_end().len();
        self.text.truncate(len);
        self.segments.retain_mut(|segment| {
            segment.range.end = segment.range.end.min(len);
            segment.range.start < segment.range.end
        });
    }
}

/// Everything in `text` that can be clicked, in order.
fn links(text: &str) -> Vec<Range<usize>> {
    let mut found = urls(text);
    let outside: Vec<_> = aliases(text)
        .into_iter()
        .filter(|alias| {
            !found
                .iter()
                .any(|url| url.start < alias.end && alias.start < url.end)
        })
        .collect();
    found.extend(outside);
    found.sort_by_key(|range| range.start);
    found
}

/// Finds room addresses written on their own, such as `#cafe:example.org`.
fn aliases(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for (start, _) in text.match_indices('#') {
        if text[..start]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_whitespace() && !"([{<\"'„".contains(before))
        {
            continue;
        }
        let rest = &text[start + 1..];
        let Some(colon) = rest.find(|c: char| c == ':' || c == '#' || c.is_whitespace()) else {
            continue;
        };
        if colon == 0 || !rest[colon..].starts_with(':') {
            continue;
        }
        let server = &rest[colon + 1..];
        let length = server
            .find(|c: char| !(c.is_ascii_alphanumeric() || ".-:".contains(c)))
            .unwrap_or(server.len());
        let server = server[..length].trim_end_matches(['.', '-', ':']);
        // A dot keeps notes such as `#todo:later` as plain text.
        if server.contains('.') {
            found.push(start..start + 1 + colon + 1 + server.len());
        }
    }
    found
}

/// Finds web and Matrix addresses so they can be clicked.
fn urls(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(offset) = [text[at..].find("http"), text[at..].find("matrix:")]
        .into_iter()
        .flatten()
        .min()
    {
        let start = at + offset;
        let rest = &text[start..];
        if !(rest.starts_with("https://")
            || rest.starts_with("http://")
            || rest.starts_with("matrix:"))
            || text[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        {
            at = start + 4;
            continue;
        }
        let mut end = start + rest.find(char::is_whitespace).unwrap_or(rest.len());
        while end > start && text[..end].ends_with(['.', ',', ')', '!', '?', ':', ';', '"', '\'']) {
            end -= 1;
        }
        if end > start + "matrix:".len()
            && (!rest.starts_with("matrix:") || crate::deep_link::parse(&text[start..end]).is_ok())
        {
            found.push(start..end);
        }
        at = end.max(start + 4);
    }
    found
}

pub fn plain(body: &str) -> Rich {
    let mut line = Line::default();
    line.push(body.trim_end(), Marks::default(), None);
    vec![Block::Text(line)]
}

pub fn markdown(body: &str) -> Rich {
    let content = ruma::events::room::message::RoomMessageEventContent::text_markdown(body);
    match &content.msgtype {
        ruma::events::room::message::MessageType::Text(text) => match &text.formatted {
            Some(formatted) => html(&formatted.body),
            None => plain(body),
        },
        _ => plain(body),
    }
}

pub fn html(source: &str) -> Rich {
    let document = Html::parse(source);
    let mut builder = Builder::default();
    for node in document.children() {
        builder.node(&node);
    }
    builder.flush();
    builder.blocks
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    line: Line,
    marks: Marks,
    link: Option<String>,
    lists: Vec<Option<u64>>,
    item: Option<String>,
    /// Inside a list item, so later paragraphs keep its indent.
    in_item: bool,
    align: Align,
    /// Keep spaces and line breaks as written.
    preserve: bool,
}

impl Builder {
    fn flush(&mut self) {
        self.line.trim_end();
        let mut line = std::mem::take(&mut self.line);
        if line.is_blank() {
            return;
        }
        line.align = self.align;
        let depth = self.lists.len().saturating_sub(1);
        match self.item.take() {
            Some(bullet) => self.blocks.push(Block::Item {
                depth,
                bullet,
                line,
            }),
            None if self.in_item && !self.lists.is_empty() => self.blocks.push(Block::Item {
                depth,
                bullet: String::new(),
                line,
            }),
            None => self.blocks.push(Block::Text(line)),
        }
    }

    fn text(&mut self, text: &str) {
        if self.preserve {
            self.line.push(text, self.marks, self.link.as_deref());
            return;
        }
        let mut collapsed = String::with_capacity(text.len());
        let mut space = self.line.text.is_empty() || self.line.text.ends_with(char::is_whitespace);
        for ch in text.chars() {
            // A non-breaking space is an indent the author asked for, so it stays.
            if ch.is_whitespace() && ch != '\u{a0}' {
                if !space {
                    collapsed.push(' ');
                    space = true;
                }
            } else {
                collapsed.push(ch);
                space = false;
            }
        }
        self.line.push(&collapsed, self.marks, self.link.as_deref());
    }

    fn children(&mut self, node: &NodeRef) {
        for child in node.children() {
            self.node(&child);
        }
    }

    fn nested(&mut self, node: &NodeRef) -> Vec<Block> {
        let mut inner = Builder {
            marks: self.marks,
            align: self.align,
            preserve: self.preserve,
            ..Builder::default()
        };
        inner.children(node);
        inner.flush();
        inner.blocks
    }

    fn node(&mut self, node: &NodeRef) {
        let element = match node.data() {
            NodeData::Text(text) => {
                self.text(&text.borrow());
                return;
            }
            NodeData::Element(element) => element,
            _ => {
                self.children(node);
                return;
            }
        };
        let name: &str = &element.name.local;
        let attribute = |key: &str| {
            element
                .attrs
                .borrow()
                .iter()
                .find(|attribute| &*attribute.name.local == key)
                .map(|attribute| attribute.value.to_string())
        };
        let saved = self.marks;
        let saved_align = self.align;
        let saved_preserve = self.preserve;
        if matches!(
            name,
            "p" | "div" | "td" | "th" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "span"
        ) {
            let style = attribute("style").unwrap_or_default();
            let align = attribute("align").or_else(|| style_value(&style, "text-align"));
            match align.as_deref().map(str::trim) {
                Some("center") => self.align = Align::Center,
                Some("right") | Some("end") => self.align = Align::Right,
                Some("left") | Some("start") | Some("justify") => self.align = Align::Left,
                _ => {}
            }
            if style_value(&style, "white-space").is_some_and(|value| value.starts_with("pre")) {
                self.preserve = true;
            }
        }
        match name {
            "mx-reply" | "script" | "style" | "head" => {}
            "b" | "strong" => {
                self.marks.bold = true;
                self.children(node);
            }
            "i" | "em" => {
                self.marks.italic = true;
                self.children(node);
            }
            "s" | "del" | "strike" => {
                self.marks.strike = true;
                self.children(node);
            }
            "u" | "ins" => {
                self.marks.underline = true;
                self.children(node);
            }
            "code" | "kbd" | "samp" | "tt" => {
                self.marks.code = true;
                self.children(node);
            }
            "span" if attribute("data-mx-spoiler").is_some() => {
                self.marks.spoiler = true;
                self.children(node);
            }
            "a" => {
                let previous = self.link.take();
                self.link = attribute("href");
                self.children(node);
                self.link = previous;
            }
            "input" => {
                if attribute("type").as_deref() == Some("checkbox") {
                    let mark = if attribute("checked").is_some() {
                        "\u{2611} "
                    } else {
                        "\u{2610} "
                    };
                    self.line.push(mark, self.marks, None);
                }
            }
            "img" => {
                if let Some(alt) = attribute("alt").or_else(|| attribute("title")) {
                    self.text(&alt);
                }
            }
            "br" => self.line.push("\n", self.marks, None),
            "table" => {
                self.flush();
                self.table(node);
            }
            "p" | "div" | "tr" | "details" | "summary" | "thead" | "tbody" | "tfoot" | "dl"
            | "dt" | "figure" | "figcaption" | "section" | "article" | "header" | "footer"
            | "main" | "nav" | "aside" => {
                self.flush();
                if name == "dt" {
                    self.marks.bold = true;
                }
                self.children(node);
                self.flush();
            }
            "dd" => {
                self.flush();
                // A definition sits one step in from its term.
                self.lists.push(None);
                self.lists.push(None);
                let previous = std::mem::replace(&mut self.in_item, true);
                self.children(node);
                self.flush();
                self.in_item = previous;
                self.lists.pop();
                self.lists.pop();
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.marks.bold = true;
                self.children(node);
                self.line.trim_end();
                let mut line = std::mem::take(&mut self.line);
                if !line.is_blank() {
                    line.align = self.align;
                    line.level = name[1..].parse().unwrap_or(3);
                    self.blocks.push(Block::Heading(line));
                }
            }
            "blockquote" => {
                self.flush();
                let blocks = self.nested(node);
                if !blocks.is_empty() {
                    self.blocks.push(Block::Quote(blocks));
                }
            }
            "pre" => {
                self.flush();
                let code = text_of(node);
                let code = code.trim_end_matches('\n');
                if !code.is_empty() {
                    self.blocks.push(Block::Code(code.to_owned()));
                }
            }
            "ul" | "ol" => {
                self.flush();
                let start = attribute("start")
                    .and_then(|start| start.parse().ok())
                    .unwrap_or(1);
                self.lists.push((name == "ol").then_some(start));
                self.children(node);
                self.flush();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.in_item = false;
                }
            }
            "li" => {
                self.flush();
                let bullet = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let bullet = format!("{number}.");
                        *number += 1;
                        bullet
                    }
                    _ => "•".to_owned(),
                };
                self.item = Some(bullet);
                let previous = std::mem::replace(&mut self.in_item, true);
                self.children(node);
                self.flush();
                self.in_item = previous;
            }
            "hr" => {
                self.flush();
                self.blocks.push(Block::Rule);
            }
            _ => self.children(node),
        }
        self.marks = saved;
        self.align = saved_align;
        self.preserve = saved_preserve;
    }

    /// Lays a table out as rows of cells, each cell holding its text on one or more lines.
    fn table(&mut self, node: &NodeRef) {
        let mut rows = Vec::new();
        let mut header = 0;
        let mut seen_body = false;
        fn collect(
            builder: &Builder,
            node: &NodeRef,
            rows: &mut Vec<Vec<Line>>,
            header: &mut usize,
            seen_body: &mut bool,
        ) {
            for child in node.children() {
                let NodeData::Element(element) = child.data() else {
                    continue;
                };
                match &*element.name.local {
                    "tr" => {
                        let mut cells = Vec::new();
                        let mut heading = true;
                        for cell in child.children() {
                            let NodeData::Element(cell_element) = cell.data() else {
                                continue;
                            };
                            let kind: &str = &cell_element.name.local;
                            if kind != "td" && kind != "th" {
                                continue;
                            }
                            heading &= kind == "th";
                            let align = cell_element
                                .attrs
                                .borrow()
                                .iter()
                                .find(|attribute| &*attribute.name.local == "align")
                                .map(|attribute| attribute.value.to_string());
                            let mut inner = Builder {
                                marks: builder.marks,
                                ..Builder::default()
                            };
                            inner.marks.bold |= kind == "th";
                            inner.align = match align.as_deref() {
                                Some("center") => Align::Center,
                                Some("right") => Align::Right,
                                _ => Align::Left,
                            };
                            inner.children(&cell);
                            inner.flush();
                            let mut line = Line::default();
                            for block in &inner.blocks {
                                match block {
                                    Block::Text(text) | Block::Heading(text) => line.append(text),
                                    Block::Item {
                                        bullet, line: text, ..
                                    } => {
                                        let mut item = Line::default();
                                        item.push(&format!("{bullet} "), Marks::default(), None);
                                        item.append(text);
                                        item.text = item.text.replace("\n", "");
                                        line.append(&item);
                                    }
                                    Block::Code(code) => {
                                        let mut text = Line::default();
                                        text.push(code, Marks::default(), None);
                                        line.append(&text);
                                    }
                                    _ => {}
                                }
                            }
                            line.align = inner.align;
                            cells.push(line);
                        }
                        if !cells.is_empty() {
                            if heading && !*seen_body {
                                *header += 1;
                            } else {
                                *seen_body = true;
                            }
                            rows.push(cells);
                        }
                    }
                    "thead" | "tbody" | "tfoot" => {
                        collect(builder, &child, rows, header, seen_body)
                    }
                    _ => {}
                }
            }
        }
        collect(self, node, &mut rows, &mut header, &mut seen_body);
        if !rows.is_empty() {
            self.blocks.push(Block::Table { header, rows });
        }
    }
}

/// Reads one property from an inline `style` attribute.
fn style_value(style: &str, key: &str) -> Option<String> {
    style.split(';').find_map(|rule| {
        let (name, value) = rule.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case(key)
            .then(|| value.trim().to_ascii_lowercase())
    })
}

fn text_of(node: &NodeRef) -> String {
    let mut out = String::new();
    fn walk(node: &NodeRef, out: &mut String) {
        match node.data() {
            NodeData::Text(text) => out.push_str(&text.borrow()),
            NodeData::Element(element) if &*element.name.local == "br" => out.push('\n'),
            _ => {
                for child in node.children() {
                    walk(&child, out);
                }
            }
        }
    }
    walk(node, &mut out);
    out
}

pub type OnLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

pub type OnSelect = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn document<'a>(id: &str, rich: &'a Rich, out: &mut Vec<(String, &'a str)>) {
    fn block<'a>(id: String, value: &'a Block, out: &mut Vec<(String, &'a str)>) {
        match value {
            Block::Text(line) | Block::Heading(line) | Block::Item { line, .. } => {
                out.push((id, &line.text))
            }
            Block::Code(text) => out.push((id, text)),
            Block::Quote(values) => {
                for (i, value) in values.iter().enumerate() {
                    block(format!("{id}-{i}"), value, out);
                }
            }
            Block::Rule => {}
            Block::Table { rows, .. } => {
                for (r, row) in rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        out.push((format!("{id}-{r}-{c}"), &cell.text));
                    }
                }
            }
        }
    }
    for (i, value) in rich.iter().enumerate() {
        block(format!("{id}-{i}"), value, out);
    }
}

pub fn render(
    id: &str,
    rich: &Rich,
    faded: bool,
    on_link: &OnLink,
    mark: &Selection,
    on_select: &OnSelect,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .children(rich.iter().enumerate().map(|(index, block)| {
            let above = match index.checked_sub(1).map(|i| &rich[i]) {
                None => 0.,
                // List items stay close together.
                Some(Block::Item { .. }) if matches!(block, Block::Item { .. }) => 4.,
                // A blank line between paragraphs is about one line tall.
                Some(Block::Text(_)) if matches!(block, Block::Text(_)) => 14.,
                Some(_) => 8.,
            };
            div().mt(px(above)).child(render_block(
                &format!("{id}-{index}"),
                block,
                faded,
                on_link,
                mark,
                on_select,
                cx,
            ))
        }))
        .into_any_element()
}

fn render_block(
    id: &str,
    block: &Block,
    faded: bool,
    on_link: &OnLink,
    mark: &Selection,
    on_select: &OnSelect,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let chosen = mark.range(id);
    let chosen = chosen.as_ref();
    match block {
        Block::Text(line) => render_line(id, line, faded, on_link, chosen, mark, on_select, cx),
        Block::Heading(line) => div()
            .text_size(theme.text(match line.level {
                1 => Text::Title,
                2 | 3 => Text::Large,
                _ => Text::Body,
            }))
            .child(render_line(
                id, line, faded, on_link, chosen, mark, on_select, cx,
            ))
            .into_any_element(),
        Block::Quote(blocks) => div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_3()
            .border_l_4()
            .border_color(theme.border)
            .text_color(theme.muted_foreground)
            .children(blocks.iter().enumerate().map(|(index, block)| {
                render_block(
                    &format!("{id}-{index}"),
                    block,
                    faded,
                    on_link,
                    mark,
                    on_select,
                    cx,
                )
            }))
            .into_any_element(),
        Block::Code(code) => div()
            .w_full()
            .p_2()
            .rounded(theme.radius)
            .bg(theme.secondary)
            .border_1()
            .border_color(theme.border)
            .font_family(MONO)
            .text_size(theme.text(Text::Small))
            .child(selectable(
                id,
                code,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                chosen,
                mark,
                on_link,
                on_select,
                cx,
            ))
            .into_any_element(),
        Block::Item {
            depth,
            bullet,
            line,
        } => div()
            .flex()
            .gap_2()
            .pl(px(8. + 18. * *depth as f32))
            .child(
                div()
                    .flex_none()
                    .min_w(px(14.))
                    .text_color(theme.muted_foreground)
                    .child(bullet.clone()),
            )
            .child(div().flex_1().min_w_0().child(render_line(
                id, line, faded, on_link, chosen, mark, on_select, cx,
            )))
            .into_any_element(),
        Block::Rule => div()
            .w_full()
            .h(px(1.))
            .my_1()
            .bg(theme.border)
            .into_any_element(),
        Block::Table { header, rows } => div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .children(rows.iter().enumerate().map(|(r, row)| {
                div()
                    .flex()
                    .when(r > 0, |row| row.border_t_1().border_color(theme.border))
                    .when(r < *header, |row| row.bg(theme.secondary))
                    .children(row.iter().enumerate().map(|(c, cell)| {
                        let cell_id = format!("{id}-{r}-{c}");
                        let chosen = mark.range(&cell_id);
                        div()
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1()
                            .when(c > 0, |cell| cell.border_l_1().border_color(theme.border))
                            .child(render_line(
                                &cell_id,
                                cell,
                                faded,
                                on_link,
                                chosen.as_ref(),
                                mark,
                                on_select,
                                cx,
                            ))
                    }))
            }))
            .into_any_element(),
    }
}

fn render_line(
    id: &str,
    line: &Line,
    faded: bool,
    on_link: &OnLink,
    selected: Option<&Range<usize>>,
    selection: &Selection,
    on_select: &OnSelect,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let link_color = theme.primary;
    let mut highlights = Vec::new();
    let mut code = Vec::new();
    let mut clickable = Vec::new();
    let mut targets = Vec::new();
    for segment in &line.segments {
        let marks = segment.marks;
        let mut style = HighlightStyle::default();
        if marks.bold {
            style.font_weight = Some(FontWeight::BOLD);
        }
        if marks.italic {
            style.font_style = Some(FontStyle::Italic);
        }
        if marks.strike {
            style.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            });
        }
        if marks.underline {
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: None,
                wavy: false,
            });
        }
        if marks.code {
            style.background_color = Some(theme.secondary);
            code.push((segment.range.clone(), SharedString::new_static(MONO)));
        }
        if marks.spoiler {
            style.background_color = Some(theme.muted_foreground);
            style.color = Some(theme.muted_foreground);
        }
        if let Some(link) = segment.link {
            style.color = Some(link_color);
            style.underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(link_color.opacity(0.5)),
                wavy: false,
            });
            clickable.push(segment.range.clone());
            targets.push(line.links[link].clone());
        }
        if style != HighlightStyle::default() {
            highlights.push((segment.range.clone(), style));
        }
    }
    let links = clickable.into_iter().zip(targets).collect();
    div()
        .min_w_0()
        .when(line.align == Align::Center, |line| line.text_center())
        .when(line.align == Align::Right, |line| line.text_right())
        .text_color(if faded {
            theme.muted_foreground
        } else {
            theme.foreground
        })
        .child(selectable(
            id, &line.text, highlights, code, links, selected, selection, on_link, on_select, cx,
        ))
        .into_any_element()
}

fn selectable(
    id: &str,
    text: &str,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    fonts: Vec<(Range<usize>, SharedString)>,
    links: Vec<(Range<usize>, String)>,
    selected: Option<&Range<usize>>,
    selection: &Selection,
    on_link: &OnLink,
    on_select: &OnSelect,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let range = selected.and_then(|range| {
        let start = boundary(text, range.start);
        let end = boundary(text, range.end).max(start);
        (!start.eq(&end)).then_some(start..end)
    });
    let highlights = match range {
        Some(range) => tint(&highlights, range, theme.selection.opacity(0.45)),
        None => highlights,
    };
    SelectText::new(
        id,
        StyledText::new(SharedString::from(text.to_owned()))
            .with_highlights(highlights)
            .with_font_family_overrides(fonts),
        text.to_owned(),
        links,
        on_link.clone(),
        on_select.clone(),
        selection.clone(),
    )
    .into_any_element()
}

pub(crate) fn boundary(text: &str, mut offset: usize) -> usize {
    if offset > text.len() {
        return text.len();
    }
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Paints `selection` over existing highlights. Ranges stay sorted and non-overlapping.
fn tint(
    highlights: &[(Range<usize>, HighlightStyle)],
    selection: Range<usize>,
    color: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if selection.start >= selection.end {
        return highlights.to_vec();
    }
    let paint = |mut style: HighlightStyle| {
        let hidden = style.color.is_some() && style.color == style.background_color;
        style.background_color = Some(color);
        if hidden {
            style.color = None;
        }
        style
    };
    let plain = HighlightStyle {
        background_color: Some(color),
        ..Default::default()
    };
    let mut out = Vec::new();
    let mut covered = selection.start;
    for (range, style) in highlights {
        if range.end <= selection.start {
            out.push((range.clone(), *style));
            continue;
        }
        if range.start >= selection.end {
            if covered < selection.end {
                out.push((covered..selection.end, plain));
                covered = selection.end;
            }
            out.push((range.clone(), *style));
            continue;
        }
        if range.start > covered && covered < selection.end {
            let gap = range.start.min(selection.end);
            if covered < gap {
                out.push((covered..gap, plain));
            }
        }
        if range.start < selection.start {
            out.push((range.start..selection.start, *style));
        }
        let start = range.start.max(selection.start);
        let end = range.end.min(selection.end);
        if start < end {
            out.push((start..end, paint(*style)));
            covered = end;
        }
        if range.end > selection.end {
            out.push((selection.end..range.end, *style));
        }
    }
    if covered < selection.end {
        out.push((covered..selection.end, plain));
    }
    out
}

struct SelectText {
    id: ElementId,
    block: String,
    text: StyledText,
    source: String,
    links: Vec<(Range<usize>, String)>,
    on_link: OnLink,
    on_select: OnSelect,
    selection: Selection,
}

impl SelectText {
    fn new(
        id: &str,
        text: StyledText,
        source: String,
        links: Vec<(Range<usize>, String)>,
        on_link: OnLink,
        on_select: OnSelect,
        selection: Selection,
    ) -> Self {
        Self {
            id: id.to_owned().into(),
            block: id.to_owned(),
            text,
            source,
            links,
            on_link,
            on_select,
            selection,
        }
    }
}

impl Element for SelectText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.text
            .prepaint(None, inspector_id, bounds, state, window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(None, inspector_id, bounds, state, &mut (), window, cx);
        let layout = self.text.layout().clone();
        let block = self.block.clone();
        let source = self.source.clone();
        let links = self.links.clone();
        let on_link = self.on_link.clone();
        let on_select = self.on_select.clone();
        let on_select_up = on_select.clone();
        let hitbox = hitbox.clone();
        self.selection
            .register(block.clone(), layout.clone(), hitbox.bounds);
        if hitbox.is_hovered(window) {
            let index = match layout.index_for_position(window.mouse_position()) {
                Ok(index) | Err(index) => index,
            };
            let cursor = if !self.selection.dragging()
                && links.iter().any(|(range, _)| range.contains(&index))
            {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            };
            window.set_cursor_style(cursor, &hitbox);
        }
        let selection_down = self.selection.clone();
        let selection_up = self.selection.clone();
        let block_up = block.clone();
        let layout_down = layout.clone();
        let hitbox_down = hitbox.clone();
        let source_down = source.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hitbox_down.is_hovered(window)
            {
                return;
            }
            cx.stop_propagation();
            let mut index = index_at_bounds(
                &layout_down,
                &hitbox_down.bounds,
                event.position,
                &source_down,
            );
            if event.click_count >= 2 {
                index = match layout_down.index_for_position(event.position) {
                    Ok(index) | Err(index) => boundary(&source_down, index),
                };
            }
            selection_down.begin(
                &block,
                index,
                event.click_count,
                event.modifiers.shift,
                event.position,
            );
            on_select(window, cx);
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hitbox.is_hovered(window)
                || !selection_up.dragging()
            {
                return;
            }
            cx.stop_propagation();
            selection_up.extend(event.position);
            let start = selection_up.click_index(&block_up);
            if selection_up.finish() {
                let index = match layout.index_for_position(event.position) {
                    Ok(index) | Err(index) => index,
                };
                if let Some((_, target)) = links.iter().find(|(range, _)| {
                    range.contains(&index)
                        && start.is_some_and(|start| range.start <= start && start <= range.end)
                }) {
                    on_link(target, window, cx);
                }
            }
            on_select_up(window, cx);
        });
    }
}

impl IntoElement for SelectText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

pub(super) fn index_at_bounds(
    layout: &TextLayout,
    bounds: &Bounds<Pixels>,
    position: Point<Pixels>,
    text: &str,
) -> usize {
    if position.y < bounds.top() {
        return 0;
    }
    if position.y >= bounds.bottom() {
        return text.len();
    }
    let index = match layout.index_for_position(position) {
        Ok(index) | Err(index) => boundary(text, index),
    };
    // GPUI returns the glyph under the pointer. Choose the closest caret edge,
    // including the trailing half of a glyph, as browser text selection does.
    use unicode_segmentation::UnicodeSegmentation;
    let mut edges = text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()));
    let before = edges
        .by_ref()
        .take_while(|i| *i <= index)
        .last()
        .unwrap_or(0);
    let after = text[before..]
        .graphemes(true)
        .next()
        .map_or(before, |glyph| before + glyph.len());
    match (
        layout.position_for_index(before),
        layout.position_for_index(after),
    ) {
        (Some(a), Some(b)) if a.y == b.y && position.x > (a.x + b.x) / 2. => after,
        _ => before,
    }
}

/// A short single-line preview, used for replies and thread summaries.
pub fn preview(rich: &Rich) -> String {
    let mut out = String::new();
    for block in rich {
        let text = match block {
            Block::Text(line) | Block::Heading(line) | Block::Item { line, .. } => {
                line.text.clone()
            }
            Block::Quote(_) => continue,
            Block::Code(code) => code.clone(),
            Block::Table { rows, .. } => rows
                .iter()
                .flatten()
                .map(|cell| cell.text.replace('\n', " "))
                .collect::<Vec<_>>()
                .join(" "),
            Block::Rule => continue,
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&text.replace('\n', " "));
        if out.len() > 160 {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rich: &Rich) -> Vec<String> {
        rich.iter()
            .map(|block| match block {
                Block::Text(line) => line.text.clone(),
                Block::Heading(line) => format!("# {}", line.text),
                Block::Item { bullet, line, .. } => format!("{bullet} {}", line.text),
                Block::Code(code) => format!("```{code}```"),
                Block::Quote(inner) => format!("> {}", texts(inner).join(" | ")),
                Block::Rule => "---".into(),
                Block::Table { rows, .. } => rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|cell| cell.text.clone())
                            .collect::<Vec<_>>()
                            .join(" | ")
                    })
                    .collect::<Vec<_>>()
                    .join(" / "),
            })
            .collect()
    }

    #[test]
    fn parses_common_formatting() {
        let rich = html(
            "<p>Hello <strong>world</strong></p>\n<ul>\n<li>one</li>\n<li>two</li>\n</ul>\n<pre><code>let x = 1;\n</code></pre>",
        );
        assert_eq!(
            texts(&rich),
            ["Hello world", "• one", "• two", "```let x = 1;```"]
        );
        let Block::Text(line) = &rich[0] else {
            panic!()
        };
        assert!(
            line.segments
                .iter()
                .any(|segment| segment.marks.bold && &line.text[segment.range.clone()] == "world")
        );
    }

    #[test]
    fn keeps_list_paragraphs_indented_and_non_breaking_spaces() {
        let rich = html("<ul><li><p>one</p><p>more</p></li></ul>");
        assert!(matches!(
            &rich[1],
            Block::Item { bullet, depth: 0, .. } if bullet.is_empty()
        ));
        let rich = html("<p>\u{a0}\u{a0}indented</p>");
        assert_eq!(texts(&rich), ["\u{a0}\u{a0}indented"]);
    }

    #[test]
    fn reads_tables_alignment_and_task_lists() {
        let rich = html(
            "<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td align=\"right\">2</td></tr></tbody></table>",
        );
        assert_eq!(texts(&rich), ["A | B / 1 | 2"]);
        let Block::Table { header, rows } = &rich[0] else {
            panic!()
        };
        assert_eq!(*header, 1);
        assert!(rows[1][1].align == Align::Right);
        let rich = html("<p style=\"text-align: center\">hi</p>");
        let Block::Text(line) = &rich[0] else {
            panic!()
        };
        assert!(line.align == Align::Center);
        let rich = html("<ul><li><input type=\"checkbox\" checked> done</li></ul>");
        assert_eq!(texts(&rich), ["• \u{2611} done"]);
    }

    #[test]
    fn drops_reply_fallback_and_keeps_links() {
        let rich = html(
            "<mx-reply><blockquote>old</blockquote></mx-reply>see <a href=\"https://example.org\">this</a>",
        );
        assert_eq!(texts(&rich), ["see this"]);
        let Block::Text(line) = &rich[0] else {
            panic!()
        };
        assert_eq!(line.links, ["https://example.org"]);
    }

    #[test]
    fn finds_room_addresses_outside_urls() {
        let text = "wejdź na #cafe:noevil.pl. albo (#a:b.org:8448)";
        let found: Vec<_> = links(text).into_iter().map(|range| &text[range]).collect();
        assert_eq!(found, ["#cafe:noevil.pl", "#a:b.org:8448"]);
        assert!(links("#todo:later x#a:b.org # tytuł").is_empty());
        assert_eq!(links("https://matrix.to/#/#cafe:noevil.pl").len(), 1);
    }

    #[test]
    fn finds_bare_links() {
        assert_eq!(urls("go to https://matrix.org."), [6..24]);
        assert!(urls("nohttps://x").is_empty());
        let rich = plain("ordered list:\n1. https://a.b/c");
        let Block::Text(line) = &rich[0] else {
            panic!()
        };
        assert_eq!(line.links, ["https://a.b/c"]);
    }

    #[test]
    fn markdown_becomes_bold() {
        let rich = markdown("Hello from **Huddle**!");
        let Block::Text(line) = &rich[0] else {
            panic!()
        };
        assert_eq!(line.text, "Hello from Huddle!");
        assert!(line.segments.iter().any(|segment| segment.marks.bold));
    }

    #[test]
    fn selection_splits_highlights() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let color = gpui::hsla(0.6, 0.5, 0.5, 0.4);
        let painted = tint(&[(2..6, bold)], 0..4, color);
        let ranges: Vec<_> = painted.iter().map(|(range, _)| range.clone()).collect();
        assert_eq!(ranges, vec![0..2, 2..4, 4..6]);
        assert!(painted[0].1.background_color.is_some());
        assert_eq!(painted[1].1.font_weight, Some(FontWeight::BOLD));
        assert!(painted[1].1.background_color.is_some());
        assert_eq!(painted[2].1.font_weight, Some(FontWeight::BOLD));
        assert!(painted[2].1.background_color.is_none());
    }
}
