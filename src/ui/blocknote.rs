//! Modpack descriptions as BlockNote documents (https://www.blocknotejs.org): the
//! JSON `editor.document` gives in the browser, read here and drawn with gpui
//! styled text in the launcher's style.
//!
//! A document is a list of blocks: `{ type, props, content, children }`, where
//! `content` is inline text (`{ type: "text", text, styles }` and
//! `{ type: "link", href, content }`) and `children` are nested blocks. Supported:
//!
//! - blocks: `paragraph`, `heading` (levels 1–3), `bulletListItem`,
//!   `numberedListItem` (consecutive ones count up, `props.start` restarts),
//!   `checkListItem`, `toggleListItem` (always shown open), `quote`, `codeBlock`,
//!   `divider`, `image` (loaded from its URL), `video` (a card that opens it in the
//!   browser); anything else (tables, audio, files) is skipped;
//! - block props: `textColor`, `backgroundColor`, `textAlignment`;
//! - text styles: `bold`, `italic`, `underline`, `strike`, `code`, `textColor`,
//!   `backgroundColor`; links open in the browser.
//!
//! BlockNote's named colors map onto a palette that reads on the dark background.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, FontStyle, FontWeight, HighlightStyle, Hsla, InteractiveText, IntoElement,
    ParentElement, SharedString, StrikethroughStyle, Styled, StyledText, UnderlineStyle, div,
    prelude::*, px, relative,
};
use serde_json::Value;

use crate::ui::{MONO, hex, hexa};

const WHITE: u32 = 0xffffff;
const ZINC_200: u32 = 0xe4e4e7;
const ZINC_300: u32 = 0xd4d4d8;
const ZINC_500: u32 = 0x71717a;
const BLACK: u32 = 0x000000;
/// Width of the description column; media never get wider.
pub const COLUMN_W: f32 = 720.;

// ---------------------------------------------------------------------------
// Model

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Look of a whole block (from its props).
#[derive(Clone, Copy, Default)]
pub struct BlockStyle {
    color: Option<Hsla>,
    bg: Option<Hsla>,
    align: Align,
}

pub enum Block {
    Heading(u8, Inline, BlockStyle),
    Paragraph(Inline, BlockStyle),
    /// Consecutive list items of one kind; each item is its text plus nested blocks.
    List { kind: ListKind, start: u64, items: Vec<(Inline, BlockStyle, Vec<Block>)> },
    Quote(Inline, BlockStyle),
    Code(String),
    Divider,
    /// `width` is BlockNote's preview width in px (fit to the column).
    Image { url: String, caption: String, width: f32, align: Align },
    Video { url: String, caption: String, width: f32 },
    /// Children of a block that isn't a list item, drawn indented under it.
    Indented(Vec<Block>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Numbered,
    /// Check list: whether each item is checked lives in `checks`.
    Check,
    Toggle,
}

/// Text and its styled / linked byte ranges.
#[derive(Default)]
pub struct Inline {
    text: String,
    styles: Vec<(Range<usize>, TextStyle)>,
    links: Vec<(Range<usize>, String)>,
    /// For check list items.
    checked: bool,
}

#[derive(Clone, Copy, Default)]
struct TextStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    color: Option<Hsla>,
    bg: Option<Hsla>,
}

// ---------------------------------------------------------------------------
// Reading BlockNote JSON

/// Parse a BlockNote document. Malformed JSON gives an empty document.
pub fn parse(json: &str) -> Vec<Block> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Array(blocks)) => convert(&blocks),
        Ok(_) | Err(_) => {
            tracing::warn!("description is not a BlockNote document (a JSON array of blocks)");
            Vec::new()
        }
    }
}

fn convert(blocks: &[Value]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for block in blocks {
        let kind = block["type"].as_str().unwrap_or_default();
        let props = &block["props"];
        let style = block_style(props);
        let children = block["children"].as_array().map(|c| convert(c)).unwrap_or_default();
        let list_kind = match kind {
            "bulletListItem" => Some(ListKind::Bullet),
            "numberedListItem" => Some(ListKind::Numbered),
            "checkListItem" => Some(ListKind::Check),
            "toggleListItem" => Some(ListKind::Toggle),
            _ => None,
        };
        if let Some(list_kind) = list_kind {
            let mut inline = inline(&block["content"]);
            inline.checked = props["checked"].as_bool().unwrap_or(false);
            let start = props["start"].as_u64();
            // Join the previous list if it's the same kind and not restarted.
            if let Some(Block::List { kind: k, items, .. }) = out.last_mut() {
                if *k == list_kind && start.is_none() {
                    items.push((inline, style, children));
                    continue;
                }
            }
            out.push(Block::List { kind: list_kind, start: start.unwrap_or(1), items: vec![(inline, style, children)] });
            continue;
        }
        let block = match kind {
            "paragraph" => {
                let inline = inline(&block["content"]);
                // Empty paragraphs are BlockNote's blank lines; keep them as spacing.
                Block::Paragraph(inline, style)
            }
            "heading" => {
                let level = props["level"].as_u64().unwrap_or(1).clamp(1, 3) as u8;
                Block::Heading(level, inline(&block["content"]), style)
            }
            "quote" => Block::Quote(inline(&block["content"]), style),
            "codeBlock" => Block::Code(inline(&block["content"]).text),
            "divider" => Block::Divider,
            "image" | "video" => {
                let Some(url) = props["url"].as_str().filter(|u| !u.is_empty()) else { continue };
                let url = url.to_string();
                let caption = props["caption"].as_str().unwrap_or_default().to_string();
                let width = props["previewWidth"].as_f64().map_or(COLUMN_W, |w| w as f32).min(COLUMN_W);
                if kind == "image" {
                    Block::Image { url, caption, width, align: style.align }
                } else {
                    Block::Video { url, caption, width }
                }
            }
            _ => continue,
        };
        out.push(block);
        if !children.is_empty() {
            out.push(Block::Indented(children));
        }
    }
    out
}

/// Read a markdown description (the CMS's format before BlockNote) as blocks: it is
/// turned into the BlockNote JSON it corresponds to and read like one.
pub fn parse_markdown(md: &str) -> Vec<Block> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    use serde_json::{Map, json};

    struct Open {
        kind: &'static str,
        props: Map<String, Value>,
        content: Vec<Value>,
        children: Vec<Value>,
    }
    fn open(kind: &'static str) -> Open {
        Open { kind, props: Map::new(), content: Vec::new(), children: Vec::new() }
    }
    fn finish(o: Open) -> Value {
        json!({ "type": o.kind, "props": o.props, "content": o.content, "children": o.children })
    }

    // Bottom of the stack is the document; paragraphs inside list items and quotes
    // are "" (transparent): their text joins the item's or quote's own.
    let mut stack = vec![open("doc")];
    let mut lists: Vec<Option<u64>> = Vec::new();
    let (mut bold, mut italic, mut strike) = (0u32, 0u32, 0u32);
    let mut link: Option<(String, Vec<Value>)> = None;
    let mut image: Option<(String, String)> = None;

    let text = |stack: &mut Vec<Open>, link: &mut Option<(String, Vec<Value>)>, t: &str, code: bool, styles: (u32, u32, u32)| {
        let mut st = Map::new();
        for (on, name) in [(styles.0 > 0, "bold"), (styles.1 > 0, "italic"), (styles.2 > 0, "strike"), (code, "code")] {
            if on {
                st.insert(name.into(), Value::Bool(true));
            }
        }
        let item = json!({ "type": "text", "text": t, "styles": st });
        match link {
            Some((_, parts)) => parts.push(item),
            None => stack.last_mut().unwrap().content.push(item),
        }
    };

    for event in Parser::new_ext(md, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS) {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    let top = stack.last().unwrap();
                    let joins = matches!(top.kind, "quote" | "bulletListItem" | "numberedListItem" | "checkListItem");
                    if joins && top.content.is_empty() {
                        stack.push(open(""));
                    } else if top.kind == "quote" {
                        stack.last_mut().unwrap().content.push(json!({ "type": "text", "text": "\n", "styles": {} }));
                        stack.push(open(""));
                    } else {
                        stack.push(open("paragraph"));
                    }
                }
                Tag::Heading { level, .. } => {
                    let mut o = open("heading");
                    o.props.insert("level".into(), json!((level as u8).min(3)));
                    stack.push(o);
                }
                Tag::BlockQuote(_) => stack.push(open("quote")),
                Tag::CodeBlock(_) => stack.push(open("codeBlock")),
                Tag::List(start) => lists.push(start),
                Tag::Item => {
                    let start = lists.last().copied().flatten();
                    let mut o = open(if start.is_some() { "numberedListItem" } else { "bulletListItem" });
                    if let (Some(n), Some(Some(first))) = (start, lists.last_mut()) {
                        // Only the first item carries the start; later ones count on.
                        if n != 1 {
                            o.props.insert("start".into(), json!(n));
                        }
                        *first = 1;
                    }
                    stack.push(o);
                }
                Tag::Strong => bold += 1,
                Tag::Emphasis => italic += 1,
                Tag::Strikethrough => strike += 1,
                Tag::Link { dest_url, .. } => link = Some((dest_url.to_string(), Vec::new())),
                Tag::Image { dest_url, .. } => image = Some((dest_url.to_string(), String::new())),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::BlockQuote(_) | TagEnd::CodeBlock | TagEnd::Item => {
                    let Some(done) = stack.pop() else { continue };
                    let parent = stack.last_mut().unwrap();
                    if done.kind.is_empty() {
                        parent.content.extend(done.content);
                        parent.children.extend(done.children);
                    } else if done.kind == "paragraph" && done.content.is_empty() && !done.children.is_empty() {
                        // A paragraph holding only images.
                        parent.children.extend(done.children);
                    } else {
                        let mut v = finish(done);
                        if v["type"] == "codeBlock" {
                            // Drop the trailing newline of fenced code.
                            if let Some(Value::String(t)) = v["content"].get_mut(0).map(|c| &mut c["text"]) {
                                while t.ends_with('\n') {
                                    t.pop();
                                }
                            }
                        }
                        parent.children.push(v);
                    }
                }
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::Strong => bold = bold.saturating_sub(1),
                TagEnd::Emphasis => italic = italic.saturating_sub(1),
                TagEnd::Strikethrough => strike = strike.saturating_sub(1),
                TagEnd::Link => {
                    if let Some((href, parts)) = link.take() {
                        stack.last_mut().unwrap().content.push(json!({ "type": "link", "href": href, "content": parts }));
                    }
                }
                TagEnd::Image => {
                    if let Some((url, alt)) = image.take() {
                        let block = json!({ "type": "image", "props": { "url": url, "caption": alt }, "content": [], "children": [] });
                        stack.last_mut().unwrap().children.push(block);
                    }
                }
                _ => {}
            },
            Event::Text(t) => match &mut image {
                Some((_, alt)) => alt.push_str(&t),
                None => text(&mut stack, &mut link, &t, false, (bold, italic, strike)),
            },
            Event::Code(t) => text(&mut stack, &mut link, &t, true, (bold, italic, strike)),
            Event::SoftBreak => text(&mut stack, &mut link, " ", false, (0, 0, 0)),
            Event::HardBreak => text(&mut stack, &mut link, "\n", false, (0, 0, 0)),
            Event::Rule => stack.last_mut().unwrap().children.push(json!({ "type": "divider", "props": {} })),
            Event::TaskListMarker(checked) => {
                if let Some(item) = stack.iter_mut().rev().find(|o| o.kind.ends_with("ListItem")) {
                    item.kind = "checkListItem";
                    item.props.insert("checked".into(), json!(checked));
                }
            }
            _ => {}
        }
    }
    let doc = stack.into_iter().next().map(|d| d.children).unwrap_or_default();
    convert(&doc)
}

fn block_style(props: &Value) -> BlockStyle {
    BlockStyle {
        color: props["textColor"].as_str().and_then(text_color),
        bg: props["backgroundColor"].as_str().and_then(background_color),
        align: match props["textAlignment"].as_str() {
            Some("center") => Align::Center,
            Some("right") => Align::Right,
            _ => Align::Left,
        },
    }
}

/// Flatten inline content into text with ranges.
fn inline(content: &Value) -> Inline {
    let mut out = Inline::default();
    let Some(items) = content.as_array() else { return out };
    for item in items {
        match item["type"].as_str() {
            Some("text") => push_text(&mut out, item),
            Some("link") => {
                let start = out.text.len();
                for part in item["content"].as_array().into_iter().flatten() {
                    push_text(&mut out, part);
                }
                let end = out.text.len();
                if let (Some(href), true) = (item["href"].as_str(), end > start) {
                    out.links.push((start..end, href.to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

fn push_text(out: &mut Inline, item: &Value) {
    let Some(text) = item["text"].as_str() else { return };
    let start = out.text.len();
    out.text.push_str(text);
    let s = &item["styles"];
    let flag = |name: &str| s[name].as_bool().unwrap_or(false);
    let style = TextStyle {
        bold: flag("bold"),
        italic: flag("italic"),
        underline: flag("underline"),
        strike: flag("strike"),
        code: flag("code"),
        color: s["textColor"].as_str().and_then(text_color),
        bg: s["backgroundColor"].as_str().and_then(background_color),
    };
    let plain = !(style.bold || style.italic || style.underline || style.strike || style.code)
        && style.color.is_none()
        && style.bg.is_none();
    if !plain && !text.is_empty() {
        out.styles.push((start..out.text.len(), style));
    }
}

/// BlockNote's named text colors, brightened for the dark background.
fn text_color(name: &str) -> Option<Hsla> {
    Some(hex(match name {
        "gray" => 0xa1a1aa,
        "brown" => 0xc8a27c,
        "red" => 0xf87171,
        "orange" => 0xfb923c,
        "yellow" => 0xfacc15,
        "green" => 0x4ade80,
        "blue" => 0x60a5fa,
        "purple" => 0xc084fc,
        "pink" => 0xf472b6,
        _ => return None,
    }))
}

/// BlockNote's named background colors, as dim tints.
fn background_color(name: &str) -> Option<Hsla> {
    let c = match name {
        "gray" => 0xa1a1aa,
        "brown" => 0xa16207,
        "red" => 0xef4444,
        "orange" => 0xf97316,
        "yellow" => 0xeab308,
        "green" => 0x22c55e,
        "blue" => 0x3b82f6,
        "purple" => 0xa855f7,
        "pink" => 0xec4899,
        _ => return None,
    };
    Some(hexa(c, 0.18))
}

thread_local! {
    static CACHE: RefCell<HashMap<(u64, bool), Rc<Vec<Block>>>> = RefCell::new(HashMap::new());
}

/// A description parsed once (descriptions are drawn every frame): a BlockNote
/// document, or markdown when `markdown` is set.
pub fn parse_cached(source: &str, markdown: bool) -> Rc<Vec<Block>> {
    let key = (crate::ui::skin_history::hash(source.as_bytes()), markdown);
    CACHE.with(|cache| {
        cache
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| Rc::new(if markdown { parse_markdown(source) } else { parse(source) }))
            .clone()
    })
}

// ---------------------------------------------------------------------------
// Drawing

/// Draw the blocks; `accent` colors links, bullets and quote bars, `id` keeps the
/// clickable texts' ids unique.
pub fn render(blocks: &[Block], accent: u32, id: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(blocks.iter().enumerate().map(|(i, b)| block(b, accent, &format!("{id}-{i}"))))
        .into_any_element()
}

/// Apply a block's own color, background and alignment.
fn styled(d: gpui::Div, style: &BlockStyle) -> gpui::Div {
    let d = match style.align {
        Align::Left => d,
        Align::Center => d.text_center(),
        Align::Right => d.text_right(),
    };
    d.when_some(style.color, |d, c| d.text_color(c)).when_some(style.bg, |d, bg| d.bg(bg).px_2().py_1())
}

fn paragraph_box() -> gpui::Div {
    div().text_sm().line_height(relative(1.6)).text_color(hex(ZINC_300))
}

fn block(b: &Block, accent: u32, id: &str) -> AnyElement {
    match b {
        Block::Heading(level, inline, style) => {
            let d = div().font_weight(FontWeight::BOLD).text_color(hex(WHITE)).line_height(relative(1.3));
            let d = match level {
                1 => d.text_lg().mt_2(),
                2 => d.text_base().mt_1(),
                _ => d.text_sm().text_color(hex(ZINC_200)),
            };
            styled(d, style).child(text(inline, accent, id)).into_any_element()
        }
        Block::Paragraph(inline, style) => {
            // An empty paragraph is a blank line.
            if inline.text.is_empty() {
                return div().h(px(4.)).into_any_element();
            }
            styled(paragraph_box(), style).child(text(inline, accent, id)).into_any_element()
        }
        Block::List { kind, start, items } => div()
            .flex()
            .flex_col()
            .gap_1()
            .children(items.iter().enumerate().map(|(i, (inline, style, children))| {
                let marker = marker(*kind, *start + i as u64, inline.checked, accent);
                let done = *kind == ListKind::Check && inline.checked;
                let body = styled(paragraph_box(), style)
                    .when(done, |d| d.text_color(hex(ZINC_500)))
                    .child(text(inline, accent, &format!("{id}-{i}")));
                div().flex().child(marker).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(body)
                        .when(!children.is_empty(), |d| d.child(render(children, accent, &format!("{id}-{i}-c")))),
                )
            }))
            .into_any_element(),
        Block::Quote(inline, style) => styled(
            paragraph_box().pl_3().border_l_2().border_color(hexa(accent, 0.6)).italic(),
            style,
        )
        .child(text(inline, accent, id))
        .into_any_element(),
        Block::Code(code) => div()
            .px_3()
            .py_2()
            .bg(hexa(BLACK, 0.35))
            .font_family(MONO)
            .text_xs()
            .line_height(relative(1.6))
            .text_color(hex(ZINC_200))
            .children(code.lines().map(|line| div().child(if line.is_empty() { " ".to_string() } else { line.to_string() })))
            .into_any_element(),
        Block::Divider => div().h(px(1.)).bg(hexa(WHITE, 0.08)).into_any_element(),
        Block::Image { url, caption, width, align } => image_block(url, caption, *width, *align),
        Block::Video { url, caption, width } => video_block(url, caption, *width, accent, id),
        Block::Indented(blocks) => div().pl_6().child(render(blocks, accent, id)).into_any_element(),
    }
}

fn caption(text: &str, align: Align) -> Option<gpui::Div> {
    (!text.is_empty()).then(|| {
        let d = div().mt(px(6.)).text_xs().text_color(hex(ZINC_500)).child(text.to_string());
        styled(d, &BlockStyle { align, ..Default::default() })
    })
}

fn image_block(url: &str, caption_text: &str, width: f32, align: Align) -> AnyElement {
    let body = match crate::ui::remote_image::get(url) {
        crate::ui::remote_image::Remote::Ready(image, (w, h)) => {
            let height = width * h as f32 / w.max(1) as f32;
            gpui::img(image).w(px(width)).h(px(height)).into_any_element()
        }
        // Placeholder of a typical shape until it's here.
        crate::ui::remote_image::Remote::Loading => div()
            .w(px(width))
            .h(px(width * 9. / 16.))
            .bg(hexa(WHITE, 0.04))
            .into_any_element(),
        crate::ui::remote_image::Remote::Failed => div()
            .w(px(width))
            .h(px(64.))
            .flex()
            .items_center()
            .justify_center()
            .bg(hexa(WHITE, 0.04))
            .text_xs()
            .text_color(hex(ZINC_500))
            .child(crate::i18n::t().image_load_failed)
            .into_any_element(),
    };
    let row = div().flex().w_full().map(|d| match align {
        Align::Left => d,
        Align::Center => d.justify_center(),
        Align::Right => d.justify_end(),
    });
    div().flex().flex_col().child(row.child(body)).children(caption(caption_text, align)).into_any_element()
}

/// A video: a card that opens it in the browser (the launcher doesn't play video
/// itself yet).
fn video_block(url: &str, caption_text: &str, width: f32, accent: u32, id: &str) -> AnyElement {
    let url = url.to_string();
    let height = (width * 9.0 / 16.0).round();
    let group: SharedString = format!("{id}-video").into();
    let screen = div()
        .id(group.clone())
        .group(group.clone())
        .relative()
        .w(px(width))
        .h(px(height))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_3()
        .bg(hex(BLACK))
        .border_1()
        .border_color(hexa(WHITE, 0.08))
        .cursor_pointer()
        .hover(|s| s.border_color(hexa(accent, 0.6)))
        .on_click(move |_, _, _| {
            if let Err(e) = open::that(&url) {
                tracing::warn!(error = %e, "failed to open video link");
            }
        })
        .child(
            div()
                .size(px(56.))
                .flex()
                .items_center()
                .justify_center()
                .bg(hexa(accent, 0.85))
                .group_hover(group.clone(), |s| s.bg(hex(accent)))
                .child(gpui::svg().path("icons/play.svg").size(px(22.)).text_color(hex(BLACK))),
        )
        .child(
            div()
                .font_family(MONO)
                .text_size(px(11.))
                .text_color(hexa(WHITE, 0.6))
                .child(crate::i18n::t().video_open_in_browser),
        );
    div().flex().flex_col().child(screen).children(caption(caption_text, Align::Left)).into_any_element()
}

/// The thing left of a list item: square bullet, number, pixel checkbox, or the
/// open-toggle triangle.
fn marker(kind: ListKind, number: u64, checked: bool, accent: u32) -> AnyElement {
    let slot = || div().flex_none().w(px(22.));
    match kind {
        ListKind::Bullet => slot().pt(px(9.)).child(div().size(px(4.)).bg(hex(accent))).into_any_element(),
        ListKind::Numbered => slot()
            .font_family(MONO)
            .text_sm()
            .line_height(relative(1.6))
            .text_color(hex(ZINC_500))
            .child(format!("{number}."))
            .into_any_element(),
        ListKind::Check => slot()
            .pt(px(5.))
            .child(
                div()
                    .size(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_2()
                    .border_color(if checked { hex(accent) } else { hexa(WHITE, 0.25) })
                    .when(checked, |d| d.child(div().size(px(4.)).bg(hex(accent)))),
            )
            .into_any_element(),
        ListKind::Toggle => slot()
            .text_sm()
            .line_height(relative(1.6))
            .text_color(hex(ZINC_500))
            .child("▾")
            .into_any_element(),
    }
}

/// Styled text for one block; links are clickable.
fn text(inline: &Inline, accent: u32, id: &str) -> AnyElement {
    // StyledText wants sorted, non-overlapping ranges: cut at every style / link /
    // emoji edge and combine whatever covers each piece.
    let emoji = crate::ui::emoji::ranges(&inline.text);
    let mut cuts: Vec<usize> = inline
        .styles
        .iter()
        .map(|(r, _)| r)
        .chain(inline.links.iter().map(|(r, _)| r))
        .chain(emoji.iter())
        .flat_map(|r| [r.start, r.end])
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut highlights = Vec::new();
    for pair in cuts.windows(2) {
        let piece = pair[0]..pair[1];
        let covers = |r: &Range<usize>| r.start <= piece.start && piece.end <= r.end;
        let mut style = HighlightStyle::default();
        let mut any = false;
        for (r, s) in &inline.styles {
            if !covers(r) {
                continue;
            }
            any = true;
            if s.code {
                style.background_color = Some(hexa(WHITE, 0.08));
                style.color = Some(hex(ZINC_200));
            }
            if s.bold {
                style.font_weight = Some(FontWeight::BOLD);
                style.color.get_or_insert(hex(WHITE));
            }
            if s.italic {
                style.font_style = Some(FontStyle::Italic);
            }
            if s.underline {
                style.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
            }
            if s.strike {
                style.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: Some(hex(ZINC_500)) });
                style.color = Some(hex(ZINC_500));
            }
            if let Some(c) = s.color {
                style.color = Some(c);
            }
            if let Some(bg) = s.bg {
                style.background_color = Some(bg);
            }
        }
        if inline.links.iter().any(|(r, _)| covers(r)) {
            any = true;
            style.color = Some(hex(accent));
            style.underline = Some(UnderlineStyle { thickness: px(1.), color: Some(hexa(accent, 0.5)), wavy: false });
        }
        if emoji.iter().any(covers) {
            any = true;
            style.font_family = Some(crate::ui::emoji::FONT);
        }
        if any {
            highlights.push((piece, style));
        }
    }

    let styled = StyledText::new(SharedString::from(inline.text.clone())).with_highlights(highlights);
    if inline.links.is_empty() {
        return styled.into_any_element();
    }
    let ranges: Vec<_> = inline.links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<_> = inline.links.iter().map(|(_, u)| u.clone()).collect();
    InteractiveText::new(SharedString::from(format!("bn-{id}")), styled)
        .on_click(ranges, move |i, _, cx| cx.open_url(&urls[i]))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_document() {
        let doc = r#"[
          {"id":"1","type":"heading","props":{"level":2,"textColor":"default","backgroundColor":"default","textAlignment":"left"},
           "content":[{"type":"text","text":"Title","styles":{}}],"children":[]},
          {"id":"2","type":"paragraph","props":{"textAlignment":"center"},
           "content":[{"type":"text","text":"Some ","styles":{}},{"type":"text","text":"bold","styles":{"bold":true}},
                      {"type":"text","text":" and ","styles":{}},
                      {"type":"link","href":"https://x.y","content":[{"type":"text","text":"a link","styles":{}}]}],
           "children":[{"id":"2a","type":"paragraph","props":{},"content":[{"type":"text","text":"nested","styles":{}}],"children":[]}]},
          {"id":"3","type":"numberedListItem","props":{},"content":[{"type":"text","text":"one","styles":{}}],"children":[]},
          {"id":"4","type":"numberedListItem","props":{},"content":[{"type":"text","text":"two","styles":{}}],
           "children":[{"id":"4a","type":"bulletListItem","props":{},"content":[{"type":"text","text":"sub","styles":{}}],"children":[]}]},
          {"id":"5","type":"checkListItem","props":{"checked":true},"content":[{"type":"text","text":"done","styles":{}}],"children":[]},
          {"id":"6","type":"image","props":{"url":"x"},"children":[]}
        ]"#;
        let blocks = parse(doc);
        assert!(matches!(blocks[0], Block::Heading(2, _, _)));
        let Block::Paragraph(p, style) = &blocks[1] else { panic!() };
        assert!(style.align == Align::Center);
        assert_eq!(p.text, "Some bold and a link");
        assert_eq!(p.styles[0].0, 5..9);
        assert_eq!(p.links[0], (14..20, "https://x.y".to_string()));
        assert!(matches!(&blocks[2], Block::Indented(c) if c.len() == 1));
        let Block::List { kind: ListKind::Numbered, start: 1, items } = &blocks[3] else { panic!() };
        assert_eq!(items.len(), 2);
        assert!(matches!(items[1].2[0], Block::List { kind: ListKind::Bullet, .. }));
        let Block::List { kind: ListKind::Check, items, .. } = &blocks[4] else { panic!() };
        assert!(items[0].0.checked);
        assert!(matches!(&blocks[5], Block::Image { url, .. } if url == "x"));
    }

    /// Markdown descriptions (the CMS's older format) read as the same blocks.
    #[test]
    fn reads_markdown() {
        let md = "# Title\n\nSome **bold** and [a link](https://x.y).\n\n3. three\n4. four\n   - sub\n\n- [x] done\n\n> quoted\n\n```\ncode\n```\n\n---\n\n![alt](https://img/a.png)\n";
        let blocks = parse_markdown(md);
        assert!(matches!(blocks[0], Block::Heading(1, _, _)));
        let Block::Paragraph(p, _) = &blocks[1] else { panic!() };
        assert_eq!(p.text, "Some bold and a link.");
        assert_eq!(p.styles[0].0, 5..9);
        assert_eq!(p.links[0], (14..20, "https://x.y".to_string()));
        let Block::List { kind: ListKind::Numbered, start: 3, items } = &blocks[2] else { panic!() };
        assert_eq!(items.len(), 2);
        assert!(matches!(items[1].2[0], Block::List { kind: ListKind::Bullet, .. }));
        let Block::List { kind: ListKind::Check, items, .. } = &blocks[3] else { panic!() };
        assert!(items[0].0.checked);
        assert!(matches!(&blocks[4], Block::Quote(q, _) if q.text == "quoted"));
        assert!(matches!(&blocks[5], Block::Code(c) if c == "code"));
        assert!(matches!(blocks[6], Block::Divider));
        assert!(matches!(&blocks[7], Block::Image { url, caption, .. } if url == "https://img/a.png" && caption == "alt"));
    }

    /// The sample every pack shows uses every supported block kind.
    #[test]
    fn example_uses_everything() {
        let blocks = parse(include_str!("../../assets/descriptions/example.json"));
        let has = |f: &dyn Fn(&Block) -> bool| blocks.iter().any(f);
        assert!(has(&|b| matches!(b, Block::Heading(1, ..))));
        assert!(has(&|b| matches!(b, Block::Heading(3, ..))));
        assert!(has(&|b| matches!(b, Block::Quote(..))));
        assert!(has(&|b| matches!(b, Block::Code(_))));
        assert!(has(&|b| matches!(b, Block::Divider)));
        assert!(has(&|b| matches!(b, Block::Indented(_))));
        for kind in [ListKind::Bullet, ListKind::Numbered, ListKind::Check, ListKind::Toggle] {
            assert!(has(&|b| matches!(b, Block::List { kind: k, .. } if *k == kind)));
        }
        assert!(has(&|b| matches!(b, Block::List { start: 7, .. })));
        assert!(has(&|b| matches!(b, Block::Image { .. })));
        assert!(has(&|b| matches!(b, Block::Video { .. })));
    }
}
