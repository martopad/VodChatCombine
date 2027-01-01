//! The whole sync, from a link to matching positions, on recordings of real streams.
#![allow(clippy::unwrap_used)]
#[path = "sites/drive.rs"]
mod drive;
mod sites;

use drive::{load_chat, now_or_never};
use serde_json::{Value, json};
use sites::Sites;
use std::cell::Cell;
use vcc_core::{Platform::*, feed::*, pair::*, *};

fn open(net: &Sites, site: Platform) -> Watching {
    now_or_never(Watching::open(net, site, &net.id(site))).unwrap()
}
fn search(net: &Sites, site: Platform, known: Option<&str>) -> Option<Found> {
    now_or_never(find(net, &open(net, site), None, known.map(Into::into), net.now)).unwrap()
}
fn ids(found: &Found) -> Vec<&str> {
    found.vods.iter().map(|v| v.id.as_str()).collect()
}

/// How much further into the YouTube video the same moment is, in seconds.
fn offset(b: &Broadcast, net: &Sites, pos: Pos) -> f64 {
    let clock = b.clock(Twitch, &net.id(Twitch), pos).unwrap();
    (b.locate(YouTube, clock).unwrap().1 - pos) as f64 / 1000.
}

#[test]
fn sync_matches_the_sound() {
    // The true offsets were measured by matching the sound of the two videos. Then how far off the result may
    // be, before and after chat is loaded.
    for (stream, pos, truth, times, chat) in [
        (1, Pos(7_200_000), 2.15, 1., 0.3),
        (2, Pos(3_600_000), 1.80, 1., 0.3),
        (3, Pos(7_200_000), -4.05, 1., 0.3),
        (4, Pos(14_000_000), 5.97, 4., 0.6), // the only one with "ultra low" delay
    ] {
        let net = Sites::load(stream);
        let mut b = Broadcast { vods: vec![open(&net, Twitch).vod().clone()], nudge: 0 };
        b.vods.extend(search(&net, Twitch, None).unwrap().vods.into_iter().filter(|v| v.platform == YouTube));
        let by_times = offset(&b, &net, pos);
        assert!((by_times - truth).abs() < times, "stream {stream}: {by_times} instead of {truth} before any chat is loaded");
        let mut store = Store::default();
        for p in [Twitch, YouTube] {
            let clock = b.clock(Twitch, &net.id(Twitch), pos).unwrap();
            let mut feed = Feed::new(p);
            now_or_never(load_chat(&net, &mut feed, &mut b, &mut store, clock, |_| ())).unwrap();
            assert!(store.between(Clock(0), net.now.ago(0)).any(|m| m.platform == p), "stream {stream}: no chat from {p:?}");
        }
        let by_chat = offset(&b, &net, pos);
        assert!((by_chat - truth).abs() < chat, "stream {stream}: {by_chat} instead of {truth}");
    }
}

#[test]
fn finds_the_match_from_either_site() {
    for stream in 1..=4 {
        let net = Sites::load(stream);
        for site in [Twitch, YouTube] {
            let found = search(&net, site, None).unwrap();
            assert!(ids(&found).contains(&net.id(site.other()).as_str()), "stream {stream} from {site:?}: {found:?}");
            assert_eq!(found.twitch_name, "streamer");
            assert_eq!(found.twitch_name, open(&net, Twitch).channel());
            assert_eq!(found.youtube_channel, open(&net, YouTube).channel());
        }
    }
}

#[test]
fn a_link_from_the_user_is_used_as_it_is() {
    let net = Sites::load(1);
    let link = |site: Platform, id: &str| now_or_never(find(&net, &open(&net, site), Some(id.into()), None, net.now));
    // Any finished stream will do, even one from another day.
    let videos = net.youtube["player"].as_object().unwrap();
    let another = videos.iter().find(|(id, j)| **id != net.id(YouTube) && youtube::parse_player(j).is_some()).unwrap().0;
    assert_eq!(ids(&link(Twitch, another).unwrap().unwrap())[0], another);
    assert_eq!(link(Twitch, "no-such-one").unwrap_err(), "The linked video cannot be used: this is not a finished stream.");
    // It comes once, even though the channel's list has it too.
    assert_eq!(ids(&link(YouTube, &net.id(Twitch)).unwrap().unwrap()), [net.id(Twitch)]);
    assert_eq!(link(YouTube, "999").unwrap_err(), "The linked VOD cannot be used: this VOD is not available.");
}

#[test]
fn looks_for_the_youtube_channel_in_several_places() {
    let net = Sites::load(3);
    let channel = search(&net, Twitch, None).unwrap().youtube_channel;
    // Found before: no link to look up.
    net.asked.borrow_mut().clear();
    assert!(search(&net, Twitch, Some(&channel)).is_some());
    assert_eq!(net.count("resolve_url"), 0);
    // Found before, but wrong: the link on the Twitch profile still works.
    assert!(search(&net, Twitch, Some("UCgone")).is_some());
    assert_eq!(net.count("resolve_url"), 1);
    // No link on the profile: the same name on YouTube.
    let mut net = Sites::load(3);
    net.twitch["video"]["data"]["video"]["owner"]["channel"] = Value::Null;
    assert!(search(&net, Twitch, None).is_none());
    let links = net.youtube["resolve_url"].as_object_mut().unwrap();
    let answer = links.values().next().unwrap().clone();
    links.insert("https://www.youtube.com/@streamer".into(), answer);
    assert!(search(&net, Twitch, None).is_some());
}

#[test]
fn looks_for_the_twitch_channel_in_several_places() {
    let mut net = Sites::load(1);
    assert!(search(&net, YouTube, Some("somebody_else")).is_some(), "the name found before is only tried first");
    let id = net.id(YouTube);
    for (name, about, found) in [("Streamer", "", true), ("Else", "Live on twitch.tv/streamer", true), ("Else", "", false)] {
        let details = &mut net.youtube["player"][&id]["videoDetails"];
        (details["author"], details["shortDescription"]) = (json!(name), json!(about));
        assert_eq!(search(&net, YouTube, None).is_some(), found, "{name}, {about}");
    }
    assert!(search(&net, YouTube, Some("streamer")).is_some());
}

#[test]
fn the_same_channel_is_not_searched_twice() {
    let mut net = Sites::load(1);
    let id = net.id(YouTube);
    net.youtube["player"][&id] = Value::Null;
    let link = json!({ "socialMedias": [{ "url": "https://www.youtube.com/@streamer" }] });
    net.twitch["video"]["data"]["video"]["owner"]["channel"] = link;
    assert!(search(&net, Twitch, None).is_none());
    assert_eq!((net.count("resolve_url"), net.count("browse")), (2, 1));
}

/// Takes the match out of the first page of the channel's list, and returns its entry.
fn take_match_from_list(net: &mut Sites) -> Value {
    let id = net.id(YouTube);
    let tabs = net.youtube["browse"][0]["contents"]["twoColumnBrowseResultsRenderer"]["tabs"].as_array_mut().unwrap();
    let list = tabs.iter_mut().find_map(|t| t["tabRenderer"]["content"]["richGridRenderer"]["contents"].as_array_mut()).unwrap();
    let at = list.iter().position(|v| v["richItemRenderer"]["content"]["lockupViewModel"]["contentId"] == id.as_str()).unwrap();
    list.remove(at)
}

#[test]
fn looks_through_a_long_list() {
    let mut net = Sites::load(1);
    let (found, id) = (take_match_from_list(&mut net), net.id(YouTube));
    // The list goes on with videos from weeks ago, so a stream from yesterday cannot be further down.
    assert_eq!(search(&net, Twitch, None), None);
    assert_eq!(net.count("browse"), 1);
    // Ages are rough, so a list that ends at about the right time is not the end.
    let now = net.now;
    net.now = Now(open(&net, Twitch).vod().start().0 + 14 * 86_400_000 + 43_200_000);
    net.asked.borrow_mut().clear();
    assert_eq!(search(&net, Twitch, None), None);
    assert_eq!(net.count("browse"), 2);
    // A stream from long ago can be further down. Later pages have another shape.
    net.now = now + 90 * 86_400_000;
    let found: Value = serde_json::from_str(&found.to_string().replace("23 hours", "3 months")).unwrap();
    let page =
        |items| json!({ "onResponseReceivedActions": [{ "appendContinuationItemsAction": { "continuationItems": items } }] });
    let more = |t| json!({ "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": t } } } });
    let pages = net.youtube["browse"].as_array_mut().unwrap();
    pages.extend([page(vec![more("third")]), page(vec![found, more("fourth")])]);
    net.asked.borrow_mut().clear();
    assert_eq!(ids(&search(&net, Twitch, None).unwrap())[0], id);
    assert_eq!(net.count("browse"), 3);
}

#[test]
fn asks_only_about_videos_that_could_match() {
    let net = Sites::load(1);
    search(&net, Twitch, None).unwrap();
    let listed = youtube::parse_streams(&net.youtube["browse"][0]).0.len();
    assert!(listed >= 30 && net.count("player") <= 8, "{} of {listed}", net.count("player"));
}

#[test]
fn an_edited_video_makes_the_match_unsure() {
    for site in [Twitch, YouTube] {
        let mut net = Sites::load(1);
        assert!(!search(&net, site, None).unwrap().unsure);
        let id = net.id(YouTube);
        let length = &mut net.youtube["player"][&id]["videoDetails"]["lengthSeconds"];
        *length = json!((length.as_str().unwrap().parse::<i64>().unwrap() - 300).to_string());
        assert!(search(&net, site, None).unwrap().unsure);
    }
}

#[test]
fn a_video_without_chat_does_not_hold_up_the_other() {
    let mut net = Sites::load(1);
    let id = net.id(YouTube);
    net.youtube["next"][&id] = json!({ "contents": { "twoColumnWatchNextResults": { "conversationBar": {} } } });
    let mut b = Broadcast { vods: vec![open(&net, YouTube).vod().clone()], nudge: 0 };
    let mut feed = Feed::new(YouTube);
    let clock = b.clock(YouTube, &id, Pos(7_200_000)).unwrap();
    now_or_never(load_chat(&net, &mut feed, &mut b, &mut Store::default(), clock, |_| ())).unwrap();
    assert_eq!((net.count("next"), net.count("get_live_chat_replay")), (1, 0));
    assert!(drawable(&[feed], clock).1 >= clock);
}

#[test]
fn errors_are_reported_or_worked_around() {
    let with = |what: &'static str| Sites { broken: vec![what], ..Sites::load(1) };
    for (what, site) in [("video", Twitch), ("player", YouTube)] {
        let net = with(what);
        assert_eq!(now_or_never(Watching::open(&net, site, &net.id(site))).unwrap_err(), "error 500");
    }
    for what in ["resolve_url", "browse", "player"] {
        assert_eq!(search(&with(what), Twitch, None), None, "{what}");
    }
    assert_eq!(search(&with("videos"), YouTube, None), None);
    // Only misses other parts of the stream on Twitch.
    let net = with("videos");
    assert_eq!(ids(&search(&net, Twitch, None).unwrap()), [net.id(YouTube)]);
    for (what, site) in [("comments", Twitch), ("next", YouTube), ("get_live_chat_replay", YouTube)] {
        let net = with(what);
        let mut b = Broadcast { vods: vec![open(&net, site).vod().clone()], nudge: 0 };
        let clock = b.clock(site, &net.id(site), Pos(7_200_000)).unwrap();
        let waited = Cell::new(0);
        let pause = |ms| waited.set(waited.get() + ms);
        let result = now_or_never(load_chat(&net, &mut Feed::new(site), &mut b, &mut Store::default(), clock, pause));
        assert_eq!((result, waited.get()), (Err("error 500".into()), 14_000), "{what}");
    }
}

#[test]
fn chat_comes_back_after_twitch_had_enough() {
    // For some seconds, it sends empty pages and calls them the end of the chat.
    let net = Sites::load(1);
    let mut b = Broadcast { vods: vec![open(&net, Twitch).vod().clone()], nudge: 0 };
    let clock = b.clock(Twitch, &net.id(Twitch), Pos(7_200_000)).unwrap();
    net.refuses.set(3);
    let (mut feed, mut store) = (Feed::new(Twitch), Store::default());
    now_or_never(load_chat(&net, &mut feed, &mut b, &mut store, clock, |_| ())).unwrap();
    assert!(net.refuses.get() == 0 && feed.error.is_none());
    assert!(store.between(clock - 30_000, clock).count() > 5);
}

#[test]
fn badges_are_looked_up_by_name() {
    let net = Sites::load(1);
    let badges = now_or_never(api::badges(&net, "streamer")).unwrap();
    assert_eq!(badges[&("moderator".into(), "1".into())].0, "Moderator");
    // Nothing that is not a name ends up in a request.
    assert!(now_or_never(api::badges(&net, "not a name")).is_none());
    assert!(now_or_never(api::twitch_videos(&net, "not a name")).is_empty());
    assert_eq!((net.count("badges"), net.count("videos")), (1, 0));
}

/// Paths to everything in an answer. The entries of a list are alike, so a few will do.
fn paths(v: &Value, here: String, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => o.iter().for_each(|(k, x)| paths(x, format!("{here}/{}", k.replace('/', "~1")), out)),
        Value::Array(a) => {
            (0..a.len()).filter(|i| *i < 3 || i + 2 > a.len()).for_each(|i| paths(&a[i], format!("{here}/{i}"), out))
        }
        _ => {}
    }
    out.push(here);
}

/// Replaces each part of an answer with something odd.
fn damage<T>(answer: &Value, parse: impl Fn(&Value) -> T) {
    let odd = json!([
        null,
        true,
        0,
        -1,
        1e300,
        i64::MAX,
        "",
        "x",
        "é",
        "9223372036854775807",
        "99999999-99-99T99:99:99Z",
        [],
        {},
        [[]],
        [null]
    ]);
    let (mut all, mut j) = (vec![], answer.clone());
    paths(answer, String::new(), &mut all);
    for path in all {
        let old = j.pointer(&path).unwrap().clone();
        for o in odd.as_array().unwrap() {
            *j.pointer_mut(&path).unwrap() = o.clone();
            parse(&j);
        }
        *j.pointer_mut(&path).unwrap() = old;
    }
    assert_eq!(&j, answer);
}

/// The sites change their answers without notice. Whatever comes back, the panel must not crash.
#[test]
fn no_answer_can_crash_the_parsers() {
    let net = Sites::load(3);
    let first = |v: &Value| Value::from(v.as_array().unwrap()[..3].to_vec());
    damage(&net.twitch["video"], twitch::parse_video);
    damage(&net.twitch["videos"], twitch::parse_videos);
    let page = json!({ "comments": { "pageInfo": { "hasNextPage": true }, "edges": first(&net.twitch["chat"]) } });
    damage(&json!({ "data": { "p0": page } }), |j| twitch::parse_chat(j, 1));
    let chat = json!({ "liveChatContinuation": { "actions": first(&net.youtube["chat"]) } });
    damage(&json!({ "continuationContents": chat }), youtube::parse_chat);
    for j in net.youtube["player"].as_object().unwrap().values() {
        damage(j, youtube::parse_player);
    }
    damage(&net.youtube["next"][net.id(YouTube)], youtube::parse_continuation);
    for j in net.youtube["resolve_url"].as_object().unwrap().values() {
        damage(j, youtube::parse_channel_id);
    }
    damage(&net.youtube["browse"][0], youtube::parse_streams);
}
