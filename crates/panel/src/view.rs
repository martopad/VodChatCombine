//! Drawing chat messages.
use crate::browser::{document, el};
use vcc_core::{emotes::Emotes, time::hms, twitch::Badges, *};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};

const ROWS: u32 = 250;
/// While the user reads back, keep more so the text does not move under them.
const ROWS_READING: u32 = 1500;

fn make(tag: &str, class: &str, text: &str) -> Element {
    let e = document().create_element(tag).expect("valid tag");
    if !class.is_empty() {
        e.set_class_name(class);
    }
    if !text.is_empty() {
        e.set_text_content(Some(text)); // never as HTML: this is strangers' text
    }
    e
}

fn image(url: &str, name: &str, class: &str) -> Element {
    let i = make("img", class, "");
    for (k, v) in [("src", url), ("alt", name), ("title", name), ("loading", "lazy")] {
        let _ = i.set_attribute(k, v);
    }
    i
}

pub struct Look<'a> {
    pub badges: &'a Badges,
    pub emotes: Option<&'a Emotes>,
    /// The page's own video. Messages show where they are in it.
    pub page: Option<&'a Vod>,
}

fn row(m: &ChatMsg, look: &Look) -> Element {
    let d = make("div", if m.platform == Platform::Twitch { "tw" } else { "yt" }, "");
    let add = |e: &Element| {
        let _ = d.append_child(e);
    };
    if let Kind::Highlight(h) = &m.kind {
        let _ = d.class_list().add_1("hl");
        add(&make("strong", "", h));
    }
    add(&make("time", "", &hms(look.page.map_or(0, |v| v.pos(m.clock).0))));
    for b in &m.badges {
        match b {
            Badge::Twitch { set, version } => {
                if let Some((title, url)) = look.badges.get(&(set.clone(), version.clone())) {
                    add(&image(url, title, "badge"));
                }
            }
            Badge::Image { url, name } => add(&image(url, name, "badge")),
            Badge::Role(name) => add(&make("span", "role", name)),
        }
    }
    let name = make("b", "", m.author.strip_prefix('@').unwrap_or(&m.author));
    if let Some(c) = &m.color {
        let _ = name.unchecked_ref::<HtmlElement>().style().set_property("--c", c);
    }
    add(&name);
    if !m.body.is_empty() {
        let _ = d.append_with_str_1(": ");
    }
    let replaced = look.emotes.map(|e| emotes::apply(&m.body, e));
    for s in replaced.as_ref().unwrap_or(&m.body) {
        match s {
            Span::Text(t) => {
                let _ = d.append_with_str_1(t);
            }
            Span::Image { url, name } => add(&image(url, name, "")),
        }
    }
    d
}

/// Adds messages at the bottom. `follow`: keep the newest in view.
pub fn append<'a>(msgs: impl DoubleEndedIterator<Item = &'a ChatMsg>, look: &Look, follow: bool) {
    let log = el("log");
    let mut newest: Vec<&ChatMsg> = msgs.rev().take(ROWS as usize).collect();
    newest.reverse();
    if newest.is_empty() {
        return;
    }
    for m in newest {
        let _ = log.append_child(&row(m, look));
    }
    let limit = if follow { ROWS } else { ROWS_READING };
    while log.child_element_count() > limit {
        if let Some(c) = log.first_element_child() {
            c.remove();
        }
    }
    if follow {
        log.set_scroll_top(log.scroll_height());
    }
}

pub fn clear() {
    el("log").set_text_content(None);
}
