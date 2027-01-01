//! Twitch's website API (GraphQL). Undocumented: keep every assumption about it in this file.
use crate::{
    model::*,
    time::{Pos, parse_iso},
};
use serde_json::{Value, json};
use std::{collections::HashMap, ops::Range};

pub const URL: &str = "https://gql.twitch.tv/gql";
/// The Twitch website's own public client id.
pub const CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
/// `recordedAt` is this much before the start that chat timestamps imply.
const RECORDED_AT_LAG: i64 = 1_700;

const VOD_FIELDS: &str = "id title recordedAt lengthSeconds muteInfo{mutedSegmentConnection{nodes{offset duration}}}";

/// Whole seconds as milliseconds. None for anything too long for a video.
fn secs(v: &Value) -> Option<i64> {
    Some(i64::from(i32::try_from(v.as_i64()?).ok()?) * 1000)
}
fn is_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn is_login(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Several positions of one VOD in a single request. Paging by cursor is blocked by Twitch.
/// None if the id is not a valid one, as for the other queries.
pub fn chat_query(vod: &str, positions: &[Pos]) -> Option<Value> {
    if !is_id(vod) {
        return None;
    }
    let parts: String = positions
        .iter()
        .enumerate()
        .map(|(i, p)| {
            format!(
                "p{i}:video(id:\"{vod}\"){{comments(contentOffsetSeconds:{}){{pageInfo{{hasNextPage}} edges{{node{{id createdAt contentOffsetSeconds commenter{{login displayName}} message{{userColor userBadges{{setID version}} fragments{{text emote{{emoteID}}}}}}}}}}}}}}",
                p.whole_secs()
            )
        })
        .collect();
    Some(json!({ "query": format!("query{{{parts}}}") }))
}

pub fn parse_chat(j: &Value, count: usize) -> Result<Vec<Page>, String> {
    if let Some(e) = j["errors"][0]["message"].as_str() {
        return Err(e.into());
    }
    (0..count).map(|i| parse_page(&j["data"][format!("p{i}")])).collect()
}

fn parse_page(video: &Value) -> Result<Page, String> {
    let c = &video["comments"];
    let edges = c["edges"].as_array().ok_or("Twitch sent no chat for this VOD")?;
    let mut page = Page { more: c["pageInfo"]["hasNextPage"] == true, lo: Pos(i64::MAX), ..Page::default() };
    let mut starts = vec![];
    for n in edges.iter().map(|e| &e["node"]) {
        let (Some(id), Some(clock), Some(pos)) =
            (n["id"].as_str(), n["createdAt"].as_str().and_then(parse_iso), secs(&n["contentOffsetSeconds"]).map(Pos))
        else {
            continue;
        };
        page.lo = page.lo.min(pos);
        page.hi = page.hi.max(pos);
        starts.push(clock - pos.0);
        let m = &n["message"];
        let who = &n["commenter"]; // null for deleted accounts
        page.msgs.push(ChatMsg {
            clock,
            platform: Platform::Twitch,
            id: id.into(),
            author: who["displayName"].as_str().or(who["login"].as_str()).unwrap_or("(deleted user)").into(),
            color: m["userColor"].as_str().filter(|c| is_hex_color(c)).map(Into::into),
            badges: m["userBadges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| {
                    let (set, version) = (b["setID"].as_str()?, b["version"].as_str()?);
                    (!set.is_empty()).then(|| Badge::Twitch { set: set.into(), version: version.into() })
                })
                .collect(),
            body: m["fragments"].as_array().into_iter().flatten().filter_map(parse_fragment).collect(),
            kind: Kind::Normal,
        });
    }
    if page.msgs.is_empty() {
        page.lo = Pos(0);
    }
    // Positions are whole seconds rounded down, so the smallest difference is the closest. A wide
    // spread means this is not a plain recording (a highlight, say) and the middle is the best guess.
    starts.sort_unstable();
    page.start = starts.first().map(|&min| if starts[starts.len() - 1] - min <= 2_000 { min } else { starts[starts.len() / 2] });
    Ok(page)
}

fn parse_fragment(f: &Value) -> Option<Span> {
    let text = f["text"].as_str()?;
    Some(match f["emote"]["emoteID"].as_str() {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
            Span::Image { url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0"), name: text.into() }
        }
        _ => Span::Text(text.into()),
    })
}

fn is_hex_color(c: &str) -> bool {
    c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// A Twitch VOD together with whose it is.
#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub vod: Vod,
    pub owner_id: String,
    pub owner: String,
    /// YouTube links on the channel's profile.
    pub youtube_links: Vec<String>,
}

pub fn video_query(vod: &str) -> Option<Value> {
    is_id(vod).then(|| {
        json!({ "query": format!("query{{video(id:\"{vod}\"){{{VOD_FIELDS} owner{{id login channel{{socialMedias{{url}}}}}}}}}}") })
    })
}

pub fn parse_video(j: &Value) -> Option<VideoInfo> {
    let v = &j["data"]["video"];
    let owner = &v["owner"];
    Some(VideoInfo {
        vod: parse_vod(v)?,
        owner_id: owner["id"].as_str()?.into(),
        owner: owner["login"].as_str()?.into(),
        youtube_links: owner["channel"]["socialMedias"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["url"].as_str())
            .filter(|u| u.contains("youtube.com/"))
            .map(Into::into)
            .collect(),
    })
}

/// A channel's recent VODs, newest first.
pub fn videos_query(login: &str) -> Option<Value> {
    is_login(login).then(|| {
        json!({ "query": format!("query{{user(login:\"{login}\"){{videos(first:100,type:ARCHIVE,sort:TIME){{edges{{node{{{VOD_FIELDS}}}}}}}}}}}") })
    })
}

pub fn parse_videos(j: &Value) -> Vec<Vod> {
    let edges = j["data"]["user"]["videos"]["edges"].as_array();
    edges.into_iter().flatten().filter_map(|e| parse_vod(&e["node"])).collect()
}

fn parse_vod(v: &Value) -> Option<Vod> {
    let muted = v["muteInfo"]["mutedSegmentConnection"]["nodes"].as_array();
    Some(Vod {
        platform: Platform::Twitch,
        id: v["id"].as_str()?.into(),
        title: v["title"].as_str().unwrap_or_default().into(),
        start: parse_iso(v["recordedAt"].as_str()?)? + RECORDED_AT_LAG,
        len: secs(&v["lengthSeconds"])?,
        muted: merge_ranges(
            muted
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let at = Pos(secs(&m["offset"])?);
                    Some(at..at + secs(&m["duration"])?)
                })
                .collect(),
        ),
        source: StartSource::Metadata,
    })
}

/// Twitch lists muted parts in 3 minute blocks, often back to back.
fn merge_ranges(mut r: Vec<Range<Pos>>) -> Vec<Range<Pos>> {
    r.sort_by_key(|x| x.start);
    let mut out: Vec<Range<Pos>> = vec![];
    for x in r {
        match out.last_mut() {
            Some(l) if x.start <= l.end + 1000 => l.end = l.end.max(x.end),
            _ => out.push(x),
        }
    }
    out
}

pub fn badges_query(channel: &str) -> Option<Value> {
    is_login(channel).then(|| {
        json!({ "query": format!("query{{badges{{setID version title imageURL(size:DOUBLE)}} user(login:\"{channel}\"){{broadcastBadges{{setID version title imageURL(size:DOUBLE)}}}}}}") })
    })
}

/// (set, version) -> (title, image). The channel's own badges replace the global ones.
pub type Badges = HashMap<(String, String), (String, String)>;

pub fn parse_badges(j: &Value) -> Badges {
    let lists = [&j["data"]["badges"], &j["data"]["user"]["broadcastBadges"]];
    lists
        .into_iter()
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|b| {
            let s = |k: &str| b[k].as_str().map(String::from);
            Some(((s("setID")?, s("version")?), (s("title")?, s("imageURL").filter(|u| u.starts_with("https://"))?)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, at: &str, off: i64) -> Value {
        json!({"node":{"id":id,"createdAt":at,"contentOffsetSeconds":off,"commenter":{"login":"ann","displayName":"Ann"},
            "message":{"userColor":"#008000","userBadges":[{"setID":"","version":""},{"setID":"vip","version":"1"}],
            "fragments":[{"text":"hi ","emote":null},{"text":"Kappa","emote":{"emoteID":"25"}}]}}})
    }

    #[test]
    fn chat_page() {
        let mut anon = node("c", "2026-12-31T15:52:10.900Z", 608);
        anon["node"]["commenter"] = Value::Null;
        anon["node"]["message"]["userColor"] = json!("red;x:y");
        let j = json!({"data":{"p0":{"comments":{"pageInfo":{"hasNextPage":true},"edges":[
            node("a","2026-12-31T15:51:40.864Z",579), node("b","2026-12-31T15:52:02.100Z",600), anon]}}}});
        let p = &parse_chat(&j, 1).unwrap()[0];
        assert_eq!((p.lo, p.hi, p.more, p.msgs.len()), (Pos(579_000), Pos(608_000), true, 3));
        assert_eq!(p.start, parse_iso("2026-12-31T15:42:01.864Z"));
        assert_eq!(p.msgs[0].badges, [Badge::Twitch { set: "vip".into(), version: "1".into() }]);
        assert!(matches!(&p.msgs[0].body[1], Span::Image { name, url } if name == "Kappa" && url.contains("/v2/25/")));
        assert_eq!((p.msgs[2].author.as_str(), &p.msgs[2].color), ("(deleted user)", &None));
    }

    #[test]
    fn errors_are_reported() {
        let j = json!({"errors":[{"message":"failed integrity check"}],"data":{"p0":{"comments":null}}});
        assert_eq!(parse_chat(&j, 1), Err("failed integrity check".into()));
        assert!(parse_chat(&json!({"data":{"p0":null}}), 1).is_err());
    }

    #[test]
    fn video_with_muted_parts() {
        let j = json!({"data":{"video":{"id":"1","title":"T","recordedAt":"2026-12-31T19:15:54Z","lengthSeconds":36022,
            "muteInfo":{"mutedSegmentConnection":{"nodes":[{"offset":27720,"duration":180},{"offset":27180,"duration":180},{"offset":27900,"duration":180}]}},
            "owner":{"id":"9","login":"ann","channel":{"socialMedias":[{"url":"https://x.com/a"},{"url":"https://www.youtube.com/ann"}]}}}}});
        let v = parse_video(&j).unwrap();
        assert_eq!(v.vod.muted, [Pos(27_180_000)..Pos(27_360_000), Pos(27_720_000)..Pos(28_080_000)]);
        assert_eq!(v.youtube_links, ["https://www.youtube.com/ann"]);
    }

    #[test]
    fn nothing_can_be_smuggled_into_queries() {
        for bad in ["", "ann\"){id}", "a b", "é"] {
            assert!(videos_query(bad).is_none() && badges_query(bad).is_none(), "{bad}");
        }
        assert!(videos_query("Ann_1").is_some() && badges_query("Ann_1").is_some());
        for bad in ["", "1\"){id}", "1a"] {
            assert!(video_query(bad).is_none() && chat_query(bad, &[Pos(0)]).is_none(), "{bad}");
        }
        let q = chat_query("12", &[Pos(61_500), Pos(-5)]).unwrap()["query"].to_string();
        assert!(q.contains("contentOffsetSeconds:61)") && q.contains("contentOffsetSeconds:0)"), "{q}");
    }

    #[test]
    fn nothing_can_be_smuggled_into_the_page() {
        for (id, ok) in [("25", true), ("emotesv2_3f7c", true), ("", false), ("../x", false), ("a\"b", false)] {
            let span = parse_fragment(&json!({"text":"Kappa","emote":{"emoteID":id}}));
            assert_eq!(matches!(span, Some(Span::Image { .. })), ok, "{id}");
        }
        for (color, ok) in [("#00ff7F", true), ("#00ff7", false), ("000ff7F", false), ("#00ff7G", false), ("#00ff7F0", false)] {
            assert_eq!(is_hex_color(color), ok, "{color}");
        }
    }

    #[test]
    fn start_is_the_closest_message() {
        let start = |clocks: &[i64]| {
            let at = |s: i64| format!("2026-12-31T00:00:{s:02}Z");
            let edges: Vec<_> = clocks.iter().map(|c| node("m", &at(*c), 10)).collect();
            let j = json!({"data":{"p0":{"comments":{"edges":edges}}}});
            let day = parse_iso("2026-12-31T00:00:00Z").unwrap();
            parse_chat(&j, 1).unwrap()[0].start.map(|s| (s - day) / 1000 + 10)
        };
        assert_eq!(start(&[22, 21, 20, 21]), Some(20), "positions are rounded down, so the smallest is the closest");
        assert_eq!(start(&[20, 30, 31, 32, 50]), Some(31), "not a plain recording");
        assert_eq!(start(&[]), None);
    }
}
