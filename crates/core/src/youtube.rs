//! YouTube's website API. Undocumented: keep every assumption about it in this file.
use crate::{
    model::*,
    time::{Clock, Pos, parse_iso},
    timeline::Timeline,
};
use serde_json::{Value, json};

pub const CLIENT_VERSION: &str = "2.20261222.00.00";
/// `startTimestamp` is this much later than the (corrected) start that chat implies.
const METADATA_LAG: i64 = 4_000;
/// Opens the "Live" tab of a channel.
const STREAMS_TAB: &str = "EgdzdHJlYW1z8gYECgJ6AA==";

pub fn url(endpoint: &str) -> String {
    format!("https://www.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false")
}

pub fn body(extra: Value) -> Value {
    let mut b = json!({"context":{"client":{"clientName":"WEB","clientVersion":CLIENT_VERSION,"hl":"en","gl":"US"}}});
    for (k, v) in extra.as_object().into_iter().flatten() {
        b[k] = v.clone();
    }
    b
}

pub fn chat_body(continuation: &str, pos: Pos) -> Value {
    body(json!({"continuation":continuation,"currentPlayerState":{"playerOffsetMs":pos.0.max(0).to_string()}}))
}
pub fn streams_body(channel: &str) -> Value {
    body(json!({"browseId":channel,"params":STREAMS_TAB}))
}

/// Calls `f` on every object stored under `key`, however deep.
fn walk<'a>(v: &'a Value, key: &str, f: &mut impl FnMut(&'a Value)) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, x)| {
            if k == key {
                f(x);
            }
            walk(x, key, f);
        }),
        Value::Array(a) => a.iter().for_each(|x| walk(x, key, f)),
        _ => {}
    }
}

fn text(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str().or(v["content"].as_str()) {
        return s.into();
    }
    v["runs"].as_array().into_iter().flatten().filter_map(|r| r["text"].as_str()).collect()
}

fn image(v: &Value) -> Option<String> {
    let t = v["thumbnails"].as_array()?;
    Some(t.get(1).or(t.first())?["url"].as_str().filter(|u| u.starts_with("https://"))?.into())
}

/// The token that opens a video's chat replay, if it has one.
pub fn parse_continuation(next: &Value) -> Option<String> {
    let c = &next["contents"]["twoColumnWatchNextResults"]["conversationBar"]["liveChatRenderer"]["continuations"][0];
    c["reloadContinuationData"]["continuation"].as_str().map(Into::into)
}

pub fn parse_chat(j: &Value) -> Result<Page, String> {
    if let Some(e) = j["error"]["message"].as_str() {
        return Err(e.into());
    }
    let chat = &j["continuationContents"]["liveChatContinuation"];
    if !chat.is_object() {
        return Err("YouTube sent no chat".into());
    }
    let mut page = Page { more: true, lo: Pos(i64::MAX), ..Page::default() };
    for a in chat["actions"].as_array().into_iter().flatten().map(|a| &a["replayChatItemAction"]) {
        let Some(pos) = a["videoOffsetTimeMsec"].as_str().and_then(|s| s.parse().ok()).map(Pos) else { continue };
        page.lo = page.lo.min(pos);
        page.hi = page.hi.max(pos);
        for x in a["actions"].as_array().into_iter().flatten() {
            let Some((kind, item)) = x["addChatItemAction"]["item"].as_object().and_then(|o| o.iter().next()) else { continue };
            page.msgs.extend(parse_item(kind, item, pos));
        }
    }
    if page.lo == Pos(i64::MAX) {
        page.lo = Pos(0);
    }
    Ok(page)
}

fn parse_item(kind: &str, m: &Value, at: Pos) -> Option<ChatMsg> {
    let highlight = match kind {
        "liveChatTextMessageRenderer" => None,
        "liveChatPaidMessageRenderer" | "liveChatPaidStickerRenderer" => Some(text(&m["purchaseAmountText"])),
        "liveChatMembershipItemRenderer" => {
            let t = text(&m["headerPrimaryText"]);
            Some(if t.is_empty() { text(&m["headerSubtext"]) } else { t })
        }
        "liveChatSponsorshipsGiftPurchaseAnnouncementRenderer" => {
            Some(text(&m["header"]["liveChatSponsorshipsHeaderRenderer"]["primaryText"]))
        }
        _ => return None,
    };
    // Gift announcements keep the author one level down.
    let who = if m["authorName"].is_object() { m } else { &m["header"]["liveChatSponsorshipsHeaderRenderer"] };
    Some(ChatMsg {
        clock: Clock(m["timestampUsec"].as_str()?.parse::<i64>().ok()? / 1000),
        at,
        platform: Platform::YouTube,
        id: m["id"].as_str()?.into(),
        author: text(&who["authorName"]),
        color: None,
        badges: who["authorBadges"].as_array().into_iter().flatten().filter_map(parse_badge).collect(),
        body: m["message"]["runs"].as_array().into_iter().flatten().filter_map(parse_run).collect(),
        kind: highlight.map_or(Kind::Normal, Kind::Highlight),
    })
}

fn parse_badge(b: &Value) -> Option<Badge> {
    let b = &b["liveChatAuthorBadgeRenderer"];
    let name = b["tooltip"].as_str()?.to_string();
    Some(match image(&b["customThumbnail"]) {
        Some(url) => Badge::Image { url, name },
        None => Badge::Role(name),
    })
}

fn parse_run(r: &Value) -> Option<Span> {
    if let Some(t) = r["text"].as_str() {
        return Some(Span::Text(t.into()));
    }
    let e = &r["emoji"];
    let id = e["emojiId"].as_str()?;
    if e["isCustomEmoji"] != true && !id.contains('/') {
        return Some(Span::Text(id.into())); // an ordinary emoji: its id is the character
    }
    let name = e["shortcuts"][0].as_str().unwrap_or(id).to_string();
    Some(match image(&e["image"]) {
        Some(url) => Span::Image { url, name },
        None => Span::Text(name),
    })
}

/// A YouTube stream VOD together with whose it is.
#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub vod: Vod,
    pub channel: String,
    pub author: String,
    pub description: String,
    /// The video's length does not match how long the stream ran, so its start is uncertain
    /// unless chat confirms it.
    pub edited: bool,
}

/// Chat puts a video's start this much too early. That depends on the delay that the streamer has chosen.
/// Measured by matching the sound of 31 streams with their Twitch VODs.
fn chat_bias(latency: Option<&str>) -> i64 {
    match latency {
        Some("MDE_STREAM_OPTIMIZATIONS_RENDERER_LATENCY_NORMAL") => -1_800,
        Some("MDE_STREAM_OPTIMIZATIONS_RENDERER_LATENCY_ULTRA_LOW") => 2_100,
        _ => 1_200, // low
    }
}

/// None if the video was not a live stream, or is still live.
pub fn parse_player(j: &Value) -> Option<VideoInfo> {
    let (d, m) = (&j["videoDetails"], &j["microformat"]["playerMicroformatRenderer"]);
    let live = &m["liveBroadcastDetails"];
    let started = parse_iso(live["startTimestamp"].as_str()?)?;
    let ended = parse_iso(live["endTimestamp"].as_str()?)?;
    let s = |k: &str| d[k].as_str().unwrap_or_default().to_string();
    let len = i64::from(d["lengthSeconds"].as_str().or(m["lengthSeconds"].as_str())?.parse::<u32>().ok()?) * 1000;
    Some(VideoInfo {
        vod: Vod {
            platform: Platform::YouTube,
            id: d["videoId"].as_str().or(m["externalVideoId"].as_str())?.into(),
            title: d["title"].as_str().map_or_else(|| text(&m["title"]), Into::into),
            time: Timeline::new(started - METADATA_LAG, len, Some(chat_bias(d["latencyClass"].as_str()))),
            muted: vec![],
            has_chat: false,
        },
        channel: d["channelId"].as_str().or(m["externalChannelId"].as_str()).unwrap_or_default().into(),
        author: s("author"),
        description: s("shortDescription"),
        edited: (ended - started - len).abs() > 60_000,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: String,
    /// How long ago it was streamed, at least and at most, from text like "Streamed 13d ago".
    pub age: Option<(i64, i64)>,
}

/// One page of a channel's past streams, newest first, and the token for the next page.
pub fn parse_streams(j: &Value) -> (Vec<Listed>, Option<String>) {
    let mut out: Vec<Listed> = vec![];
    walk(j, "lockupViewModel", &mut |v| {
        let Some(id) = v["contentId"].as_str() else { return };
        let mut age = None;
        walk(&v["metadata"], "metadataParts", &mut |parts| {
            for p in parts.as_array().into_iter().flatten() {
                age = age.or_else(|| parse_age(p["text"]["content"].as_str().unwrap_or_default()));
            }
        });
        out.push(Listed { id: id.into(), age });
    });
    // The page holds other "next page" tokens too; only the one at the end of the video list will do.
    let mut next = None;
    for (list, items) in [("richGridRenderer", "contents"), ("appendContinuationItemsAction", "continuationItems")] {
        walk(j, list, &mut |l| {
            for c in l[items].as_array().into_iter().flatten().map(|i| &i["continuationItemRenderer"]) {
                walk(c, "continuationCommand", &mut |t| next = next.take().or(t["token"].as_str().map(String::from)));
            }
        });
    }
    (out, next)
}

fn parse_age(s: &str) -> Option<(i64, i64)> {
    let s = s.strip_suffix(" ago")?;
    let at = s.find(|c: char| c.is_ascii_digit())?;
    let digits = s[at..].bytes().take_while(u8::is_ascii_digit).count();
    let n = i64::from(s[at..at + digits].parse::<u16>().ok()?);
    let unit = match s[at + digits..].trim() {
        u if u.starts_with("mo") => 30 * 24 * 60,
        u if u.starts_with('y') => 365 * 24 * 60,
        u if u.starts_with('w') => 7 * 24 * 60,
        u if u.starts_with('d') => 24 * 60,
        u if u.starts_with('h') => 60,
        u if u.starts_with('m') => 1,
        u if u.starts_with('s') => 0,
        _ => return None,
    } * 60_000;
    Some((n * unit, (n + 1) * unit))
}

pub fn parse_channel_id(resolved: &Value) -> Option<String> {
    let id = resolved["endpoint"]["browseEndpoint"]["browseId"].as_str()?;
    id.starts_with("UC").then(|| id.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(pos: &str, kind: &str, item: Value) -> Value {
        json!({"replayChatItemAction":{"videoOffsetTimeMsec":pos,"actions":[{"addChatItemAction":{"item":{kind:item}}}]}})
    }
    fn msg(id: &str, usec: &str) -> Value {
        json!({"id":id,"timestampUsec":usec,"authorName":{"simpleText":"@bob"},"message":{"runs":[{"text":"hi "},
            {"emoji":{"emojiId":"🪐","shortcuts":[":ringed_planet:"],"image":{"thumbnails":[{"url":"https://a/1"}]}}},
            {"emoji":{"emojiId":"UCx/abc","isCustomEmoji":true,"shortcuts":[":wave:"],"image":{"thumbnails":[{"url":"https://a/2"}]}}}]},
            "authorBadges":[{"liveChatAuthorBadgeRenderer":{"icon":{"iconType":"MODERATOR"},"tooltip":"Moderator"}}]})
    }

    #[test]
    fn chat_page() {
        let mut paid = msg("p", "1000030100000");
        paid["purchaseAmountText"] = json!({"simpleText":"$5.00"});
        let gift = json!({"id":"g","timestampUsec":"1000031000000","header":{"liveChatSponsorshipsHeaderRenderer":{
            "authorName":{"simpleText":"@cat"},"primaryText":{"runs":[{"text":"Sent "},{"text":"5 gift memberships"}]}}}});
        let j = json!({"continuationContents":{"liveChatContinuation":{"actions":[
            act("0","liveChatTextMessageRenderer",msg("early","999000000000")),
            act("0","liveChatViewerEngagementMessageRenderer",json!({"id":"x","timestampUsec":"1"})),
            act("10000","liveChatTextMessageRenderer",msg("a","1000010050000")),
            act("20000","liveChatTextMessageRenderer",msg("b","1000020000000")),
            act("30000","liveChatPaidMessageRenderer",paid), act("31000","liveChatSponsorshipsGiftPurchaseAnnouncementRenderer",gift)]}}});
        let p = parse_chat(&j).unwrap();
        assert_eq!((p.lo, p.hi, p.more, p.msgs.len()), (Pos(0), Pos(31_000), true, 5));
        assert_eq!((p.msgs[1].at, p.msgs[1].clock), (Pos(10_000), Clock(1_000_010_050)));
        assert_eq!(p.msgs[1].body[1], Span::Text("🪐".into()));
        assert!(matches!(&p.msgs[1].body[2], Span::Image { name, .. } if name == ":wave:"));
        assert_eq!(p.msgs[1].badges, [Badge::Role("Moderator".into())]);
        assert_eq!(p.msgs[3].kind, Kind::Highlight("$5.00".into()));
        assert_eq!((p.msgs[4].author.as_str(), &p.msgs[4].kind), ("@cat", &Kind::Highlight("Sent 5 gift memberships".into())));
        // Two messages near the end of a video.
        let j = json!({"continuationContents":{"liveChatContinuation":{"actions":[
            act("9000","liveChatTextMessageRenderer",msg("a","1000009000000")), act("8000","liveChatTextMessageRenderer",msg("b","1000008000000"))]}}});
        assert_eq!(parse_chat(&j).map(|p| (p.lo, p.hi)), Ok((Pos(8_000), Pos(9_000))));
        let j = json!({"continuationContents":{"liveChatContinuation":{}}});
        assert_eq!(parse_chat(&j).map(|p| (p.lo, p.hi)), Ok((Pos(0), Pos(0))));
        assert_eq!(parse_chat(&json!({"error":{"message":"busy"}})), Err("busy".into()));
    }

    #[test]
    fn memberships() {
        let item = |head: &str, text: &str| json!({"id":"m","timestampUsec":"1000","authorName":{"simpleText":"@bob"},head:{"runs":[{"text":text}]}});
        for head in ["headerPrimaryText", "headerSubtext"] {
            let m = parse_item("liveChatMembershipItemRenderer", &item(head, "Member for 5 months"), Pos(0)).unwrap();
            assert_eq!(m.kind, Kind::Highlight("Member for 5 months".into()));
        }
        assert_eq!(parse_item("liveChatPlaceholderItemRenderer", &item("headerSubtext", ""), Pos(0)), None);
    }

    #[test]
    fn emoji() {
        let run = |id: &str, custom: Value, image: Value| {
            parse_run(&json!({"emoji":{"emojiId":id,"isCustomEmoji":custom,"image":image}}))
        };
        let image = json!({"thumbnails":[{"url":"https://a/1"}]});
        assert_eq!(run("😂", Value::Null, image.clone()), Some(Span::Text("😂".into())));
        for (id, custom) in [("UC1/2", Value::Null), ("x", json!(true))] {
            assert!(matches!(run(id, custom, image.clone()), Some(Span::Image { .. })), "{id}");
        }
        assert_eq!(run("UC1/2", json!(true), json!({"thumbnails":[{"url":"javascript:x"}]})), Some(Span::Text("UC1/2".into())));
    }

    #[test]
    fn requests() {
        let b = chat_body("tok", Pos(61_500));
        assert_eq!((&b["continuation"], &b["currentPlayerState"]["playerOffsetMs"]), (&json!("tok"), &json!("61500")));
        assert_eq!(chat_body("tok", Pos(-5))["currentPlayerState"]["playerOffsetMs"], "0");
        assert_eq!(b["context"]["client"]["clientVersion"], CLIENT_VERSION);
    }

    #[test]
    fn ages() {
        const MIN: i64 = 60_000;
        const DAY: i64 = 1440 * MIN;
        for (text, unit) in [
            ("seconds", 0),
            ("minutes", MIN),
            ("min", MIN),
            ("h", 60 * MIN),
            ("hours", 60 * MIN),
            ("d", DAY),
            ("days", DAY),
            ("w", 7 * DAY),
            ("weeks", 7 * DAY),
            ("mo", 30 * DAY),
            ("months", 30 * DAY),
            ("y", 365 * DAY),
            ("years", 365 * DAY),
        ] {
            for s in [format!("Streamed 13 {text} ago"), format!("Streamed 13{text} ago")] {
                assert_eq!(parse_age(&s), Some((13 * unit, 14 * unit)), "{s}");
            }
        }
        for bad in ["178K views", "Streamed 5 ages ago", "Streamed ago", "13 days", "Streamed 99999999999999999999 years ago"] {
            assert_eq!(parse_age(bad), None, "{bad}");
        }
    }

    #[test]
    fn stream_list() {
        let more = |t: &str| json!({"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":t}}}});
        let item = json!({"richItemRenderer":{"content":{"lockupViewModel":{"contentId":"lDqR9cHtAH8","metadata":{"lockupMetadataViewModel":
            {"metadata":{"contentMetadataViewModel":{"metadataRows":[{"metadataParts":[{"text":{"content":"51K views"}},{"text":{"content":"Streamed 1h ago"}}]}]}}}}}}}});
        let first = json!({"header":{"popup":[more("wrong")]},"tabs":[{"richGridRenderer":{"contents":[item, more("right")]}}],"zzz":[more("wrong too")]});
        let (list, next) = parse_streams(&first);
        assert_eq!(list, [Listed { id: "lDqR9cHtAH8".into(), age: Some((3_600_000, 7_200_000)) }]);
        assert_eq!(next.as_deref(), Some("right"));
        let later =
            json!({"onResponseReceivedActions":[{"appendContinuationItemsAction":{"continuationItems":[item, more("third")]}}]});
        assert_eq!(parse_streams(&later).1.as_deref(), Some("third"));
    }

    #[test]
    fn player() {
        let mut j = json!({"videoDetails":{"videoId":"lDqR9cHtAH8","title":"T","lengthSeconds":"23626","channelId":"UC1","author":"Ann","shortDescription":"d"},
            "microformat":{"playerMicroformatRenderer":{"liveBroadcastDetails":{"startTimestamp":"2026-12-31T13:05:17+00:00","endTimestamp":"2026-12-31T19:38:51+00:00"}}}});
        let v = parse_player(&j).unwrap();
        let start = parse_iso("2026-12-31T13:05:13Z").unwrap();
        assert_eq!((v.vod.start(), v.edited), (start, false));
        // Chat corrects that, depending on the delay of the stream.
        for (mode, bias) in [("NORMAL", -1_800), ("LOW", 1_200), ("ULTRA_LOW", 2_100)] {
            j["videoDetails"]["latencyClass"] = json!(format!("MDE_STREAM_OPTIMIZATIONS_RENDERER_LATENCY_{mode}"));
            let mut time = parse_player(&j).unwrap().vod.time;
            time.hear(&[], (1..9).map(|i| (Pos(i * 60_000), start + i * 60_000)));
            assert_eq!(time.clock(Pos(0)), start + bias, "{mode}");
        }
        j["videoDetails"]["lengthSeconds"] = json!("20000");
        assert!(parse_player(&j).unwrap().edited);
        j["microformat"] = Value::Null;
        assert!(parse_player(&j).is_none(), "an ordinary upload");
    }
}
