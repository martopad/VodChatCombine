//! The two sites, played back from recordings of real streams. examples/live makes the recordings.
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use vcc_core::{
    Now, Platform,
    api::{Ask, Net},
};

pub struct Sites {
    pub twitch: Value,
    pub youtube: Value,
    /// When it was recorded.
    pub now: Now,
    /// What was asked for, such as "videos" or "player".
    pub asked: RefCell<Vec<String>>,
    /// What to answer with an error instead.
    pub broken: Vec<&'static str>,
    /// How many more requests for chat Twitch answers with empty pages.
    pub refuses: Cell<usize>,
    /// The answer of any other site.
    pub extra: Value,
}

impl Sites {
    pub fn load(stream: usize) -> Self {
        let text = [
            include_str!("stream1.json"),
            include_str!("stream2.json"),
            include_str!("stream3.json"),
            include_str!("stream4.json"),
        ][stream - 1];
        let mut j: Value = serde_json::from_str(text).expect("a recording");
        Self {
            now: Now(j["recorded"].as_i64().expect("a recording")),
            twitch: j["twitch"].take(),
            youtube: j["youtube"].take(),
            asked: RefCell::default(),
            broken: vec![],
            refuses: Cell::default(),
            extra: Value::Null,
        }
    }

    /// The id of the recorded VOD.
    pub fn id(&self, p: Platform) -> String {
        let id = match p {
            Platform::Twitch => self.twitch["video"]["data"]["video"]["id"].as_str().map(String::from),
            Platform::YouTube => self.youtube["next"].as_object().and_then(|o| o.keys().next().cloned()),
        };
        id.expect("a recording")
    }

    pub fn count(&self, what: &str) -> usize {
        self.asked.borrow().iter().filter(|a| *a == what).count()
    }

    pub fn answer(&self, ask: &Ask) -> Result<Value, String> {
        let body = ask.body.as_ref().unwrap_or(&Value::Null);
        let query = body["query"].as_str().unwrap_or_default();
        let what = if ask.url == vcc_core::twitch::URL {
            let kinds = [("comments(", "comments"), ("videos(", "videos"), ("badges{", "badges"), ("video(", "video")];
            kinds.into_iter().find(|(start, _)| query.contains(start)).map(|k| k.1)
        } else if ask.url.starts_with("https://www.youtube.com/youtubei/v1/") {
            ask.url.split(['/', '?']).rev().nth(1)
        } else {
            Some("extra")
        };
        let what = what.unwrap_or_default();
        self.asked.borrow_mut().push(what.into());
        if self.broken.contains(&what) {
            return Err("error 500".into());
        }
        let quoted = query.split('"').nth(1).unwrap_or_default();
        let by = |key: &str| self.youtube[what].get(body[key].as_str().unwrap_or_default());
        Ok(match what {
            "comments" => self.twitch_chat(query, quoted),
            "video" if quoted == self.id(Platform::Twitch) => self.twitch["video"].clone(),
            "video" => json!({ "data": { "video": null } }),
            "videos" if quoted.eq_ignore_ascii_case("streamer") => self.twitch["videos"].clone(),
            "videos" => json!({ "data": { "user": null } }),
            "badges" => {
                json!({ "data": { "badges": [{ "setID": "moderator", "version": "1", "title": "Moderator", "imageURL": "https://example.com/mod" }] } })
            }
            "resolve_url" => by("url").ok_or("error 404")?.clone(),
            "player" => by("videoId").cloned().unwrap_or(json!({ "playabilityStatus": { "status": "ERROR" } })),
            "next" => by("videoId").cloned().unwrap_or(json!({ "contents": { "twoColumnWatchNextResults": {} } })),
            "browse" => self.list(body),
            "get_live_chat_replay" => self.youtube_chat(body),
            "extra" => self.extra.clone(),
            _ => return Err("error 404".into()),
        })
    }

    /// Starts 14 messages early and holds 59 in all.
    fn twitch_chat(&self, query: &str, vod: &str) -> Value {
        let all = self.twitch["chat"].as_array().expect("a recording");
        let len = self.twitch["video"]["data"]["video"]["lengthSeconds"].as_i64().expect("a recording");
        let (mut data, mut errors) = (json!({}), vec![]);
        let refuse = self.refuses.replace(self.refuses.get().saturating_sub(1)) > 0;
        for (i, rest) in query.split("contentOffsetSeconds:").skip(1).enumerate() {
            let at: i64 = rest.split(')').next().and_then(|n| n.parse().ok()).expect("a position");
            let key = format!("p{i}");
            if vod != self.id(Platform::Twitch) {
                data[key] = Value::Null;
            } else if refuse {
                data[key] = json!({ "comments": { "pageInfo": { "hasNextPage": false }, "edges": [] } });
            } else if at > len + 2 {
                errors.push(json!({ "message": "service error", "path": [key, "comments"] }));
            } else {
                let first = all.partition_point(|e| e["node"]["contentOffsetSeconds"].as_i64() < Some(at)).saturating_sub(14);
                let end = all.len().min(first + 59);
                data[key] = json!({ "comments": { "pageInfo": { "hasNextPage": end < all.len() }, "edges": all[first..end] } });
            }
        }
        if errors.is_empty() { json!({ "data": data }) } else { json!({ "errors": errors, "data": data }) }
    }

    /// Holds what stands at position 0, and 49 messages on either side.
    fn youtube_chat(&self, body: &Value) -> Value {
        let all = self.youtube["chat"].as_array().expect("a recording");
        let pos = |a: &Value| a["replayChatItemAction"]["videoOffsetTimeMsec"].as_str().and_then(|p| p.parse::<i64>().ok());
        let at = body["currentPlayerState"]["playerOffsetMs"].as_str().and_then(|p| p.parse::<i64>().ok());
        let (zero, rest) = all.split_at(all.partition_point(|a| pos(a) <= Some(0)));
        let here = rest.partition_point(|a| pos(a) < at);
        let some = [zero, &rest[here.saturating_sub(49)..rest.len().min(here + 49)]].concat();
        json!({ "continuationContents": { "liveChatContinuation": { "actions": some } } })
    }

    /// The first page of a channel's streams, or the one after the page with this token.
    fn list(&self, body: &Value) -> Value {
        let pages = self.youtube["browse"].as_array().expect("a recording");
        let after = |t: &Value| pages.iter().position(|p| vcc_core::youtube::parse_streams(p).1.as_deref() == t.as_str());
        let channel = self.youtube["resolve_url"].as_object().and_then(|o| o.values().next());
        let channel = channel.and_then(vcc_core::youtube::parse_channel_id);
        let next = match (&body["continuation"], &body["browseId"]) {
            (Value::Null, id) => (id.as_str() == channel.as_deref()).then_some(0),
            (token, _) => after(token).map(|i| i + 1),
        };
        next.and_then(|i| pages.get(i)).cloned().unwrap_or(json!({}))
    }
}

impl Net for Sites {
    async fn ask(&self, ask: Ask) -> Result<Value, String> {
        self.answer(&ask)
    }
}
