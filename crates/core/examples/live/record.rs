//! Turns answers of the real sites into test data, without anything personal. tests/sites/mod.rs plays it back.
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use vcc_core::{Now, api::Ask};

/// Parts that are large and that the code never reads.
const DROP: [&str; 17] = [
    "accessibility",
    "authorPhoto",
    "contentImage",
    "contextMenuEndpoint",
    "engagementPanels",
    "itemSectionRenderer",
    "menuButton",
    "playerOverlays",
    "responseContext",
    "results",
    "secondaryResults",
    "thumbnail",
    "ticker",
    "timestampText",
    "topbar",
    "watchEndpoint",
    "webCommandMetadata",
];
/// Times, numbers, and the sites' own names for things.
const KEEP: [&str; 19] = [
    "contentOffsetSeconds",
    "createdAt",
    "duration",
    "emoteID",
    "endTimestamp",
    "hasNextPage",
    "iconType",
    "isCustomEmoji",
    "latencyClass",
    "lengthSeconds",
    "offset",
    "recordedAt",
    "setID",
    "startTimestamp",
    "timestampUsec",
    "tooltip",
    "userColor",
    "version",
    "videoOffsetTimeMsec",
];

/// Sorts the answers by what was asked for.
pub fn record(seen: &[(Ask, Value)], streamer: &str, now: Now) -> String {
    let mut s = Scrub { streamer: streamer.to_lowercase(), names: HashMap::new() };
    let mut twitch = json!({});
    let mut youtube = json!({ "resolve_url": {}, "browse": [], "player": {}, "next": {} });
    let (mut twitch_chat, mut youtube_chat) = (BTreeMap::new(), BTreeMap::new());
    for (ask, answer) in seen {
        let body = ask.body.as_ref().unwrap_or(&Value::Null);
        let answer = s.scrub("", answer).unwrap_or_default();
        if let Some(q) = body["query"].as_str() {
            if q.contains("comments(") {
                let pages = answer["data"].as_object().into_iter().flatten();
                for e in pages.filter_map(|(_, p)| p["comments"]["edges"].as_array()).flatten() {
                    let n = &e["node"];
                    twitch_chat
                        .insert((n["contentOffsetSeconds"].as_i64(), n["createdAt"].to_string(), e.to_string()), e.clone());
                }
            } else {
                twitch[if q.contains("videos(") { "videos" } else { "video" }] = answer;
            }
            continue;
        }
        match ask.url.split(['/', '?']).rev().nth(1).unwrap_or_default() {
            "get_live_chat_replay" => {
                for a in answer["continuationContents"]["liveChatContinuation"]["actions"].as_array().into_iter().flatten() {
                    let at = a["replayChatItemAction"]["videoOffsetTimeMsec"].as_str().and_then(|p| p.parse::<i64>().ok());
                    youtube_chat.insert((at, a.to_string()), a.clone());
                }
            }
            "browse" => youtube["browse"].as_array_mut().expect("made above").push(answer),
            endpoint => {
                let key = if endpoint == "resolve_url" { "url" } else { "videoId" };
                if let Some(k) = body[key].as_str().and_then(|k| s.text(key, k)) {
                    youtube[endpoint][k] = answer;
                }
            }
        }
    }
    twitch["chat"] = twitch_chat.into_values().collect();
    youtube["chat"] = youtube_chat.into_values().collect();
    lines(&json!({ "recorded": now.0, "twitch": twitch, "youtube": youtube }), 0) + "\n"
}

struct Scrub {
    streamer: String,
    /// The same name or id always gets the same replacement.
    names: HashMap<String, String>,
}

impl Scrub {
    /// Only keeps what is known to be harmless.
    fn scrub(&mut self, key: &str, v: &Value) -> Option<Value> {
        match v {
            _ if DROP.contains(&key) => None,
            Value::Object(o) => {
                let kept: Map<_, _> = o.iter().filter_map(|(k, x)| Some((k.clone(), self.scrub(k, x)?))).collect();
                (!kept.is_empty()).then(|| kept.into())
            }
            Value::Array(a) => {
                let kept: Vec<_> = a.iter().filter_map(|x| self.scrub(key, x)).collect();
                (a.is_empty() || !kept.is_empty()).then(|| kept.into())
            }
            Value::String(s) => self.text(key, s).map(Value::from),
            Value::Null => Some(Value::Null),
            _ => KEEP.contains(&key).then(|| v.clone()),
        }
    }

    fn text(&mut self, key: &str, s: &str) -> Option<String> {
        let (low, n) = (s.replace(' ', "").to_lowercase(), self.names.len() + 1);
        let (kind, new) = match key {
            "content" if s.ends_with(" ago") || s.ends_with(" views") => return Some(s.into()),
            "login" if low == self.streamer => return Some("streamer".into()),
            "displayName" | "author" if low == self.streamer => return Some("Streamer".into()),
            "url" if low.ends_with(&format!("youtube.com/@{}", self.streamer)) => {
                return Some("https://www.youtube.com/@streamer".into());
            }
            "shortDescription" if low.contains(&format!("twitch.tv/{}", self.streamer)) => {
                return Some("Live on twitch.tv/streamer".into());
            }
            "title" | "text" | "content" | "author" | "shortDescription" | "shortcuts" => return Some(blank(s)),
            "simpleText" if !s.starts_with('@') => return Some(blank(s)),
            "emojiId" if !s.contains('/') => return Some(s.into()), // the character itself
            "browseId" if !s.starts_with("UC") => return Some(s.into()), // one of YouTube's own pages
            _ if KEEP.contains(&key) => return Some(s.into()),
            "login" | "displayName" => ("viewer", format!("viewer{n}")),
            "simpleText" => ("handle", format!("@viewer{n}")),
            "id" if s.bytes().all(|b| b.is_ascii_digit()) => ("number", format!("{}", 1000 + n)),
            "id" => ("message", format!("message{n}")),
            "videoId" | "externalVideoId" | "contentId" => ("video", format!("video-{n:05}")),
            "channelId" | "externalChannelId" | "browseId" => ("channel", format!("UCchannel{n}")),
            "token" | "continuation" => ("token", format!("token{n}")),
            "emojiId" => ("emoji", format!("UCchannel/emoji{n}")),
            "url" if s.contains("youtube.com/") => ("link", format!("https://www.youtube.com/link{n}")),
            "url" => ("image", format!("https://example.com/{n}")),
            _ => return None,
        };
        Some(self.names.entry(format!("{kind} {s}")).or_insert(new).clone())
    }
}

/// Only the shape of what someone wrote.
fn blank(s: &str) -> String {
    let shape = |c: char| match c {
        c if c.is_alphabetic() => 'x',
        c if c.is_numeric() => '0',
        c => c,
    };
    s.chars().take(20).map(shape).collect()
}

/// JSON with one message per line.
fn lines(v: &Value, depth: usize) -> String {
    let pad = " ".repeat(depth);
    let all: Vec<_> = match v {
        Value::Object(o) if depth < 3 => o.iter().map(|(k, x)| format!("{pad}{}:{}", json!(k), lines(x, depth + 1))).collect(),
        Value::Array(a) if depth < 3 => a.iter().map(|x| format!("{pad}{x}")).collect(),
        _ => return v.to_string(),
    };
    let (open, close) = if v.is_object() { ('{', '}') } else { ('[', ']') };
    format!("{open}\n{}\n{pad}{close}", all.join(",\n"))
}
