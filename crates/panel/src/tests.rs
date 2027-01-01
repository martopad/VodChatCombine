//! The whole panel in a real browser. Only Firefox's extension functions, the two players and the two sites are
//! stand-ins; panel.html, panel.css and background.js are the real ones.
#![allow(clippy::unwrap_used)]
use super::*;
use js_sys::Array;
use serde_json::Value;
use sites::Sites;
use wasm_bindgen_test::*;

#[path = "../../core/tests/sites/mod.rs"]
mod sites;

wasm_bindgen_test_configure!(run_in_browser);

type Answer = Closure<dyn Fn(String, Option<String>, Option<String>) -> Array>;

#[wasm_bindgen(module = "/src/tests/page.js")]
extern "C" {
    fn open(site: &str, id: &str, t: f64, saved: &str, now: f64, background: &str, answer: &Answer);
    async fn close();
    fn look() -> String;
    fn change(player: &str, what: &str);
}

/// Opens a VOD page with the panel in it, two hours into the stream.
async fn start(site: Platform, net: Sites, saved: Value) -> Rc<Sites> {
    const T: f64 = 7_200.;
    close().await;
    for old in ["panel", "style"] {
        if let Some(e) = document().get_element_by_id(&format!("test-{old}")) {
            e.remove();
        }
    }
    let html = include_str!("../../../extension/panel.html");
    let body = html.split("<body>").nth(1).and_then(|h| h.split("</body>").next()).expect("a body");
    let css = include_str!("../../../extension/panel.css");
    let page = document().create_element("div").unwrap();
    page.set_id("test-panel");
    let _ = page.set_attribute("style", "height:400px; display:flex; flex-direction:column; position:relative");
    page.set_inner_html(&format!("<style>{css}</style>{body}"));
    document().body().unwrap().append_child(&page).unwrap();

    let net = Rc::new(net);
    let sites = net.clone();
    let answer = Answer::new(move |url: String, client_id: Option<String>, body: Option<String>| {
        let client_id = client_id.map(|c| if c == twitch::CLIENT_ID { twitch::CLIENT_ID } else { "another" });
        let ask = Ask { url, client_id, body: body.and_then(|b| serde_json::from_str(&b).ok()) };
        let (status, text) = match sites.answer(&ask) {
            Ok(j) => (200, j.to_string()),
            Err(e) => (e.trim_start_matches("error ").parse().unwrap_or(500), String::new()),
        };
        Array::of2(&status.into(), &text.into())
    });
    let background = include_str!("../../../extension/background.js");
    let name = serde_json::to_value(site).unwrap();
    open(name.as_str().unwrap(), &net.id(site), T, &saved.to_string(), net.now.0 as f64, background, &answer);
    answer.forget();
    spawn_local(run());
    net
}

async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..250 {
        if f() {
            return;
        }
        sleep(40).await;
    }
    panic!("never happened: {what}. Status: {}. Page: {}", text("status"), look());
}
async fn in_sync() {
    until("in sync", || text("status") == "Both chats, in sync" && count("#log .tw") > 0 && count("#log .yt") > 0).await;
}

fn page() -> Value {
    serde_json::from_str(&look()).unwrap()
}
fn text(id: &str) -> String {
    el(id).text_content().unwrap_or_default()
}
fn count(css: &str) -> u32 {
    document().query_selector_all(css).unwrap().length()
}
/// When the messages on screen were written, as shown next to them.
fn times() -> Vec<String> {
    let rows = document().query_selector_all("#log time").unwrap();
    (0..rows.length()).map(|i| rows.item(i).unwrap().text_content().unwrap()).collect()
}
fn is(id: &str, attribute: &str) -> bool {
    el(id).get_attribute(attribute).as_deref() == Some("true")
}
fn event(id: &str, name: &str) {
    el(id).dispatch_event(&web_sys::Event::new(name).unwrap()).unwrap();
}

fn click(id: &str) {
    el(id).click();
}
fn choose_option(id: &str, name: &str) {
    el(id).unchecked_into::<HtmlSelectElement>().set_value(name);
    event(id, "change");
}
/// Presses "Use it" after pasting a link.
fn paste(link: &str) {
    el("link").unchecked_into::<HtmlInputElement>().set_value(link);
    document().query_selector("#pair button").unwrap().unwrap().unchecked_into::<web_sys::HtmlElement>().click();
}
/// How much further the embedded player is than the page's, in seconds.
fn ahead() -> f64 {
    let p = page();
    p["partner"]["t"].as_f64().unwrap() - p["host"]["t"].as_f64().unwrap()
}

#[wasm_bindgen_test]
async fn shows_both_chats_in_order() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    assert!(is("to-twitch", "aria-pressed") && !is("to-youtube", "aria-pressed"));
    assert!(times()[0].starts_with("1:59:"), "starts with what was said just before");
    until("new messages arrive", || times().last().unwrap().starts_with("2:00:")).await;
    assert!(times().is_sorted(), "{:?}", times());
    assert_eq!(page()["cookies"], false, "requests must not be tied to the user's accounts");
}

#[wasm_bindgen_test]
async fn switches_there_and_back() {
    // The true offset between these two was measured by matching their sound.
    for (site, offset) in [(Platform::Twitch, 2.15), (Platform::YouTube, -2.15)] {
        let (here, there) = if site == Platform::Twitch { ("to-twitch", "to-youtube") } else { ("to-youtube", "to-twitch") };
        start(site, Sites::load(1), json!({})).await;
        in_sync().await;
        change("host", r#"{"vol":0.3}"#);
        click(there);
        until("it says so", || is(there, "aria-busy")).await;
        until("the other video shows", || page()["shown"] == true && is(there, "aria-pressed")).await;
        until("only it can be heard", || {
            let p = page();
            p["host"]["paused"] == true && p["partner"]["paused"] == false && p["partner"]["muted"] == false
        })
        .await;
        assert_eq!(page()["partner"]["vol"], 0.3);
        let at = page()["partner"]["t"].as_f64().unwrap();
        click(here);
        until("the page's own video shows", || page()["shown"] == false && page()["host"]["paused"] == false).await;
        let back = page()["host"]["t"].as_f64().unwrap();
        assert!((at - back - offset).abs() < 2., "from {at} to {back}, offset {offset}");
        assert!(page()["partner"]["paused"] == true && is(here, "aria-pressed"));
    }
}

#[wasm_bindgen_test]
async fn lines_the_videos_up() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    event("to-youtube", "pointerenter");
    until("it is loaded out of sight", || page()["partner"]["paused"] == true && page()["partner"]["ready"] == true).await;
    assert_eq!(page()["shown"], false);
    click("to-youtube");
    until("it lines up", || page()["partner"]["paused"] == false && (ahead() - 2.15).abs() < 0.5).await;
    until("it shows", || page()["shown"] == true).await;
}

#[wasm_bindgen_test]
async fn skips_the_muted_part_by_itself() {
    let mut net = Sites::load(1);
    let muted = json!({ "mutedSegmentConnection": { "nodes": [{ "offset": 7_260, "duration": 180 }] } });
    net.twitch["video"]["data"]["video"]["muteInfo"] = muted;
    start(Platform::Twitch, net, json!({})).await;
    in_sync().await;
    change("host", r#"{"at":7254}"#);
    until("YouTube takes over", || page()["shown"] == true).await;
    let t = page()["host"]["t"].as_f64().unwrap();
    assert!((7_258. ..7_260.).contains(&t), "just before the silence, not at {t}");
}

#[wasm_bindgen_test]
async fn asks_about_the_muted_part_if_told_to() {
    let mut net = Sites::load(1);
    let muted = json!({ "mutedSegmentConnection": { "nodes": [{ "offset": 7_190, "duration": 180 }] } });
    net.twitch["video"]["data"]["video"]["muteInfo"] = muted;
    start(Platform::Twitch, net, json!({ "settings": r#"{"auto":"ask"}"# })).await;
    until("it offers YouTube", || !el("banner").hidden()).await;
    assert!(text("banner-text").starts_with("Twitch is muted here for 2:"), "{}", text("banner-text"));
    assert_eq!(page()["shown"], false);
    click("banner-go");
    until("YouTube shows", || page()["shown"] == true && el("banner").hidden()).await;
}

#[wasm_bindgen_test]
async fn a_vod_can_be_linked_by_hand() {
    let mut net = Sites::load(1);
    let id = net.id(Platform::YouTube);
    net.youtube["resolve_url"] = json!({});
    start(Platform::Twitch, net, json!({})).await;
    until("it gives up", || text("status").starts_with("No matching YouTube VOD found.")).await;
    until("Twitch works alone", || count("#log .tw") > 0).await;
    assert!(el("to-youtube").unchecked_into::<HtmlButtonElement>().disabled());
    paste("https://www.twitch.tv/videos/5");
    assert_eq!(text("status"), "That is not a link to a YouTube VOD.");
    paste(&format!("https://youtu.be/{id}?si=x"));
    in_sync().await;
    until("it is saved", || page()["saved"]["match:Twitch:1001"] == id.as_str()).await;
    // It is remembered, until the link is cleared.
    let saved = page()["saved"].clone();
    let mut net = Sites::load(1);
    net.youtube["resolve_url"] = json!({});
    start(Platform::Twitch, net, saved).await;
    in_sync().await;
    paste("");
    until("it is forgotten", || page()["saved"]["match:Twitch:1001"].is_null()).await;
}

#[wasm_bindgen_test]
async fn problems_are_explained() {
    for (what, message, requests) in [
        ("video", "error 500", 1),
        ("comments", "Twitch chat: error 500. Retrying.", 2),
        ("get_live_chat_replay", "YouTube chat: error 500. Retrying.", 6), // three places at once
    ] {
        let net = start(Platform::Twitch, Sites { broken: vec![what], ..Sites::load(1) }, json!({})).await;
        until(message, || text("status") == message).await;
        assert!(net.count(what) <= requests + 1, "asks again only after a while");
    }
    let mut net = Sites::load(1);
    let id = net.id(Platform::YouTube);
    net.youtube["next"][&id] = json!({ "contents": { "twoColumnWatchNextResults": {} } });
    start(Platform::Twitch, net, json!({})).await;
    until("no chat", || text("status") == "YouTube has no chat replay, so sync is approximate." && count("#log .tw") > 0).await;
}

#[wasm_bindgen_test]
async fn chat_waits_for_adverts() {
    // The player then reports the advert's own time.
    let advert = || change("host", r#"{"ad":true,"at":0}"#);
    let over = |at| change("host", &json!({ "ad": false, "at": at }).to_string());
    let waits = || text("status") == "Chat is paused during the advert.";
    start(Platform::YouTube, Sites::load(1), json!({})).await;
    advert(); // the page opens with one
    until("the first advert", waits).await;
    assert!(times().is_empty(), "there is no moment to show yet");
    over(7_200);
    in_sync().await;
    assert!(times()[0].starts_with("1:59:"));

    let before = text("log");
    advert(); // in the middle of the video
    until("the second advert", waits).await;
    let during = text("log");
    assert!(during.starts_with(&before), "stays on screen");
    sleep(600).await;
    assert_eq!(text("log"), during, "and stands still");
    over(7_203);
    until("chat goes on", || text("log").len() > during.len()).await;
    assert!(text("log").starts_with(&during), "from where it was");
    in_sync().await;
}

#[wasm_bindgen_test]
async fn strangers_cannot_put_code_into_the_page() {
    const EVIL: &str = r#"<img src=x onerror="document.title='evil'"><script>document.title='evil'</script>"#;
    let mut net = Sites::load(1);
    for m in net.twitch["chat"].as_array_mut().unwrap() {
        m["node"]["message"]["fragments"] = json!([{ "text": EVIL, "emote": null }]);
        m["node"]["commenter"]["displayName"] = json!(EVIL);
        m["node"]["message"]["userColor"] = json!("red;background:url(x)");
    }
    for m in net.youtube["chat"].as_array_mut().unwrap() {
        let item = &mut m["replayChatItemAction"]["actions"][0]["addChatItemAction"]["item"]["liveChatTextMessageRenderer"];
        if item.is_object() {
            item["message"]["runs"] = json!([{ "text": EVIL }, { "emoji": { "emojiId": "a/b", "shortcuts": [EVIL], "image": { "thumbnails": [{ "url": "javascript:1" }] } } }]);
            item["authorName"]["simpleText"] = json!(EVIL);
        }
    }
    start(Platform::Twitch, net, json!({})).await;
    in_sync().await;
    assert!(text("log").matches(EVIL).count() >= 4, "shown as it was typed");
    assert_eq!(count("#log script, #log [onerror], #log [src='x'], #log [src^='javascript'], #log [style]"), 0);
    sleep(200).await;
    assert_ne!(document().title(), "evil");
}

#[wasm_bindgen_test]
async fn says_when_the_sync_may_be_off() {
    // As if the connection to YouTube failed all the time: every message is late by another amount.
    let mut net = Sites::load(1);
    for (i, m) in net.youtube["chat"].as_array_mut().unwrap().iter_mut().enumerate() {
        let item = &mut m["replayChatItemAction"]["actions"][0]["addChatItemAction"]["item"]["liveChatTextMessageRenderer"];
        if let Some(t) = item["timestampUsec"].as_str().and_then(|t| t.parse::<i64>().ok()) {
            item["timestampUsec"] = json!((t + (i as i64 * 7 % 40) * 1_000_000).to_string());
        }
    }
    start(Platform::Twitch, net, json!({})).await;
    until("not sure", || text("status") == "Both chats, but the sync may be off here.").await;
    until("both chats are there", || count("#log .tw") > 0 && count("#log .yt") > 0).await;
}

#[wasm_bindgen_test]
async fn settings_apply_and_are_kept() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    assert!(el("settings").hidden());
    click("gear");
    assert!(!el("settings").hidden() && is("gear", "aria-expanded"));
    // Every option on the page means something to the code.
    for (list, options) in [("filter", ["twitch", "youtube", "both"]), ("auto", ["ask", "off", "auto"])] {
        assert_eq!(count(&format!("#{list} option")), 3);
        for o in options {
            choose_option(list, o);
            until("it is saved", || {
                page()["saved"]["settings"].as_str().is_some_and(|s| s.contains(&format!("\"{list}\":\"{o}\"")))
            })
            .await;
        }
    }
    choose_option("filter", "youtube");
    choose_option("auto", "off");
    click("times");
    until("only YouTube's chat shows, with times", || {
        // Hidden elements have no height.
        let seen = |css: &str| document().query_selector(css).unwrap().is_some_and(|e| e.scroll_height() > 0);
        seen("#log .yt") && !seen("#log .tw") && seen("#log .yt time")
    })
    .await;
    for _ in 0..3 {
        click("more");
    }
    click("less");
    assert_eq!(text("nudge"), "+1.0 s");
    until("it is saved", || page()["saved"]["nudge:streamer"] == "1000").await;
    let saved = page()["saved"].clone();
    // The next VOD of the same streamer.
    start(Platform::Twitch, Sites::load(1), saved).await;
    in_sync().await;
    assert_eq!((chosen::<Filter>("filter"), chosen::<AutoMode>("auto")), (Filter::YouTube, AutoMode::Off));
    assert!(checked("times") && !checked("emotes"));
    assert_eq!(text("nudge"), "+1.0 s");
}

#[wasm_bindgen_test]
async fn reading_back_is_not_disturbed() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    let log = el("log");
    let at_end = || log.scroll_height() - log.scroll_top() - log.client_height() < 60;
    assert!(at_end() && el("bottom").hidden());
    log.set_scroll_top(0);
    until("it offers a way back", || !el("bottom").hidden()).await;
    sleep(1_500).await; // new messages arrive
    assert_eq!(log.scroll_top(), 0);
    click("bottom");
    assert!(at_end() && el("bottom").hidden());
}

#[wasm_bindgen_test]
async fn only_so_many_messages_are_kept() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    let msg = |i: i64| ChatMsg {
        clock: Clock(i),
        at: Pos(0),
        platform: Platform::Twitch,
        id: i.to_string(),
        author: "a".into(),
        color: None,
        badges: vec![],
        body: vec![Span::Text(i.to_string())],
        kind: Kind::Normal,
    };
    let look = view::Look { badges: &Badges::new(), emotes: None, page: None };
    let all: Vec<_> = (0..4_000).map(msg).collect();
    view::append(all.iter(), &look, true);
    assert_eq!(count("#log div"), 250);
    assert!(text("log").ends_with("a: 3999"));
    for part in all.chunks(200) {
        view::append(part.iter(), &look, false);
    }
    assert_eq!(count("#log div"), 1_500, "more while reading back");
}

#[wasm_bindgen_test]
async fn emote_services_are_only_asked_if_wanted() {
    // The recordings have all words replaced by x.
    let mut net = Sites::load(1);
    net.extra = json!({ "emotes": [{ "id": "01A", "name": "xxx" }, { "id": "01B", "name": "xxxx" }] });
    let net = start(Platform::Twitch, net, json!({})).await;
    in_sync().await;
    assert_eq!((net.count("extra"), count("#log img[src*='7tv']")), (0, 0));
    click("emotes");
    until("emotes show", || count("#log img[src*='7tv']") > 0).await;
}

#[wasm_bindgen_test]
async fn hands_the_page_back() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    click("hide");
    until("the page hides the panel", || page()["hidden"] == true).await;
}

#[wasm_bindgen_test]
async fn a_crash_is_reported() {
    start(Platform::Twitch, Sites::load(1), json!({})).await;
    in_sync().await;
    close().await;
    browser::show_crash("a test");
    assert!(text("status").contains("Reload the page"));
}
