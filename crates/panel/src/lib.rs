//! The combined chat panel. Runs in an extension page placed over the site's own chat.
mod api;
mod browser;
mod view;

use browser::{background, document, el, now, save, sleep};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use vcc_core::{
    emotes::Emotes,
    feed::{Feed, Store, drawable},
    switch::{AutoMode, Cmd, PlayerState, Side, Switcher},
    twitch::Badges,
    *,
};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::spawn_local;
use web_sys::{HtmlButtonElement, HtmlInputElement, HtmlSelectElement};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    filter: String,
    auto: AutoMode,
    times: bool,
    emotes: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self { filter: "both".into(), auto: AutoMode::Auto, times: false, emotes: false }
    }
}

/// What player.js and background.js report.
#[derive(Deserialize)]
struct Poll {
    player: Option<PlayerState>,
    partner: Option<PlayerState>,
    mounted: Option<String>,
    #[serde(default)]
    shown: bool,
    #[serde(default)]
    dark: bool,
}

struct App {
    settings: Settings,
    saved: HashMap<String, String>,
    host: Platform,
    host_id: String,
    b: Broadcast,
    switcher: Switcher,
    feeds: [Feed; 2],
    store: Store,
    /// YouTube videos whose chat can be opened, and those that have none.
    continuations: HashMap<String, String>,
    no_chat: Vec<String>,
    /// An advert is playing.
    ad: bool,
    badges: Badges,
    emotes: Emotes,
    emotes_for: Option<String>,
    /// Chat is on screen up to this moment.
    drawn: Option<i64>,
    follow: bool,
    searching: bool,
    note: String,
    /// The matched YouTube VOD was cut, and no chat confirms where it starts.
    unsure: bool,
    /// Twitch name that the fine-tuning is saved under.
    streamer: String,
}

type Shared = Rc<RefCell<App>>;

#[wasm_bindgen(start)]
pub fn main() {
    spawn_local(run());
}

async fn run() {
    let _ = background::<bool>(&json!({"op":"hello"})).await;
    let saved = browser::load_storage().await;
    let first = loop {
        if let Some(Poll { player: Some(p), mounted, shown, .. }) = background(&json!({"op":"poll"})).await {
            break (p, mounted, shown);
        }
        sleep(300).await;
    };
    let (host, mounted, shown) = first;
    let app = Rc::new(RefCell::new(App {
        settings: saved.get("settings").and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default(),
        saved,
        host: host.site,
        host_id: host.id,
        b: Broadcast::default(),
        switcher: mounted.map_or_else(Switcher::default, |m| Switcher::resume(m, shown)),
        feeds: [Feed::new(Platform::Twitch), Feed::new(Platform::YouTube)],
        store: Store::default(),
        continuations: HashMap::new(),
        no_chat: vec![],
        ad: false,
        badges: Badges::new(),
        emotes: Emotes::new(),
        emotes_for: None,
        drawn: None,
        follow: true,
        searching: true,
        note: String::new(),
        unsure: false,
        streamer: String::new(),
    }));
    if app.borrow().host == Platform::Twitch {
        let _ = document().body().map(|b| b.class_list().add_1("on-twitch"));
    }
    wire(&app);
    app.borrow().show_settings();
    spawn_local(pair(app.clone()));

    loop {
        if let Some(poll) = background::<Poll>(&json!({"op":"poll"})).await {
            let cmds = app.borrow_mut().step(poll);
            send(&app, cmds).await;
            load_chat(&app);
            app.borrow_mut().draw();
        }
        sleep(if app.borrow().switcher.in_motion() { 70 } else { 250 }).await;
    }
}

async fn send(app: &Shared, cmds: Vec<Cmd>) {
    if !cmds.is_empty() {
        let _ = background::<bool>(&json!({"op":"run","cmds":cmds})).await;
    }
    app.borrow().show_state();
}

impl App {
    fn step(&mut self, poll: Poll) -> Vec<Cmd> {
        let _ = document().body().map(|b| b.class_list().toggle_with_force("dark", poll.dark));
        self.ad = poll
            .partner
            .as_ref()
            .filter(|_| self.switcher.active == Side::Partner)
            .or(poll.player.as_ref())
            .is_some_and(|p| p.ad);
        match poll.player {
            Some(h) if h.id == self.host_id => self.switcher.tick(now(), &h, poll.partner.as_ref(), &self.b, self.settings.auto),
            _ => vec![],
        }
    }

    fn feed(&mut self, p: Platform) -> &mut Feed {
        &mut self.feeds[usize::from(p == Platform::YouTube)]
    }

    fn redraw(&mut self) {
        self.drawn = None;
    }

    /// Adds VODs of the same stream, or replaces ones already known.
    fn add_vods(&mut self, vods: Vec<Vod>) {
        for v in vods {
            if self.b.get(v.platform, &v.id).is_none() {
                self.feed(v.platform).restart();
                self.b.vods.push(v);
            }
        }
        self.redraw();
    }

    fn draw(&mut self) {
        let Some(clock) = self.switcher.clock() else { return };
        let (from, to) = drawable(&self.feeds, clock);
        let zero = self.b.get(self.host, &self.host_id).map_or(0, |v| v.start);
        let look = view::Look { badges: &self.badges, emotes: self.settings.emotes.then_some(&self.emotes), zero };
        // Jumped: back by more than jitter, or ahead past what is loaded.
        let after = match self.drawn {
            Some(d) if to > d - 3_000 && from <= d => d,
            _ => {
                view::clear();
                self.follow = true;
                from - 1
            }
        };
        if to > after {
            view::append(self.store.between(after, to), &look, self.follow);
        }
        self.drawn = Some(after.max(to));
    }

    fn status(&self) -> String {
        if let Some(f) = self.feeds.iter().find(|f| f.error.is_some() && self.b.has(f.platform)) {
            return format!("{} chat: {}. Retrying.", f.platform.name(), f.error.as_deref().unwrap_or_default());
        }
        if !self.note.is_empty() {
            return self.note.clone();
        }
        if self.ad {
            return "Chat is paused during the advert.".into();
        }
        let other = self.host.other();
        if self.searching {
            return format!("Looking for this stream on {}…", other.name());
        }
        let Some(clock) = self.switcher.clock() else { return "Waiting for the video…".into() };
        if self.b.locate(other, clock).is_none() {
            return format!("{} has no video of this part.", other.name());
        }
        if let Some((v, _)) = self.b.locate(Platform::YouTube, clock) {
            if self.no_chat.contains(&v.id) {
                let end = if self.unsure { "and the video was edited, so sync may be off." } else { "so sync is approximate." };
                return format!("YouTube has no chat replay, {end}");
            }
        }
        "Both chats, in sync".into()
    }

    fn show_state(&self) {
        let here = if self.switcher.active == Side::Host { self.host } else { self.host.other() };
        let going = self.switcher.moving_to(self.host);
        for (id, p) in [("to-twitch", Platform::Twitch), ("to-youtube", Platform::YouTube)] {
            let b: HtmlButtonElement = el(id).unchecked_into();
            b.set_disabled(!self.b.has(p) && p != self.host);
            let _ = b.set_attribute("aria-pressed", if here == p { "true" } else { "false" });
            let _ = b.set_attribute("aria-busy", if going == Some(p) { "true" } else { "false" });
        }
        set_text("status", &self.status());

        let ask = (self.settings.auto == AutoMode::Ask && going.is_none())
            .then(|| self.switcher.muted_soon(self.host, &self.b))
            .flatten();
        let (text, go) = match (&self.switcher.problem, ask) {
            (Some((t, url)), _) => (t.clone(), url.as_ref().map(|_| "Open it there")),
            (None, Some(ms)) => (format!("Twitch is muted here for {}.", time::hms(ms)), Some("Watch on YouTube")),
            _ => (String::new(), None),
        };
        el("banner").set_hidden(text.is_empty());
        el("banner-close").set_hidden(self.switcher.problem.is_none());
        set_text("banner-text", &text);
        set_text("banner-go", go.unwrap_or_default());
        el("banner-go").set_hidden(go.is_none());
        el("bottom").set_hidden(self.follow);
    }

    fn show_settings(&self) {
        let s = &self.settings;
        el("filter").unchecked_into::<HtmlSelectElement>().set_value(&s.filter);
        let auto = match s.auto {
            AutoMode::Auto => "auto",
            AutoMode::Ask => "ask",
            AutoMode::Off => "off",
        };
        el("auto").unchecked_into::<HtmlSelectElement>().set_value(auto);
        el("times").unchecked_into::<HtmlInputElement>().set_checked(s.times);
        el("emotes").unchecked_into::<HtmlInputElement>().set_checked(s.emotes);
        let log = el("log").class_list();
        for (class, on) in [("only-twitch", s.filter == "twitch"), ("only-youtube", s.filter == "youtube"), ("times", s.times)] {
            let _ = log.toggle_with_force(class, on);
        }
        set_text("nudge", &format!("{:+.1} s", self.b.nudge as f64 / 1000.));
        set_text("link-label", &format!("Link to the matching {} VOD", self.host.other().name()));
    }

    fn change_settings(&mut self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings);
        save("settings".into(), serde_json::to_string(&self.settings).ok());
        self.show_settings();
        self.redraw();
    }

    fn remember(&mut self, key: String, value: String) {
        if self.saved.get(&key) != Some(&value) {
            self.saved.insert(key.clone(), value.clone());
            save(key, Some(value));
        }
    }
}

/// Changing text that is already right would make screen readers repeat it.
fn set_text(id: &str, text: &str) {
    let e = el(id);
    if e.text_content().as_deref() != Some(text) {
        e.set_text_content(Some(text));
    }
}

fn load_chat(app: &Shared) {
    for i in 0..2 {
        let req = {
            let App { feeds, b, store, switcher, no_chat, .. } = &mut *app.borrow_mut();
            switcher.clock().and_then(|c| feeds[i].plan(b, store, c, now(), no_chat))
        };
        let Some(req) = req else { continue };
        let app = app.clone();
        spawn_local(async move {
            let result = async {
                let mut token = app.borrow().continuations.get(&req.vod).cloned();
                if req.platform == Platform::YouTube && token.is_none() {
                    token = api::youtube_continuation(&req.vod).await?;
                    match &token {
                        Some(t) => drop(app.borrow_mut().continuations.insert(req.vod.clone(), t.clone())),
                        None => return Ok(None),
                    }
                }
                api::chat(&req, token.as_deref()).await.map(Some)
            }
            .await;
            let a = &mut *app.borrow_mut();
            match result {
                Ok(Some(pages)) => a.feeds[i].apply(&req, pages, &mut a.b, &mut a.store),
                Ok(None) => {
                    a.no_chat.push(req.vod.clone());
                    a.feeds[i].restart();
                }
                Err(e) => a.feeds[i].fail(&req, e, now()),
            }
        });
    }
}

/// Learns about the page's own VOD, then looks for the same stream on the other site.
async fn pair(app: Shared) {
    let (host, id) = {
        let mut a = app.borrow_mut();
        a.searching = true;
        a.note.clear();
        let other = a.host.other();
        a.b.vods.retain(|v| v.platform != other);
        a.feed(other).restart();
        (a.host, a.host_id.clone())
    };
    let result = match host {
        Platform::Twitch => pair_twitch(&app, &id).await,
        Platform::YouTube => pair_youtube(&app, &id).await,
    };
    let login = {
        let mut a = app.borrow_mut();
        a.searching = false;
        a.note = match result {
            Err(e) => e,
            Ok(()) if !a.b.has(host.other()) => {
                format!("No matching {} VOD found. You can paste its link in Settings.", host.other().name())
            }
            Ok(()) => String::new(),
        };
        let key = format!("nudge:{}", a.streamer);
        a.b.nudge = a.saved.get(&key).and_then(|n| n.parse().ok()).unwrap_or(0);
        a.show_settings();
        a.show_state();
        a.b.vods.iter().find(|v| v.platform == Platform::Twitch).map(|v| v.id.clone())
    };
    // Badges and emotes belong to the Twitch channel, whichever site we are on.
    if let Some(vod) = login {
        if let Ok(info) = api::twitch_video(&vod).await {
            app.borrow_mut().emotes_for = Some(info.owner_id);
            if let Some(b) = api::badges(&info.owner).await {
                let mut a = app.borrow_mut();
                a.badges = b;
                a.redraw();
            }
        }
    }
    load_emotes(app).await;
}

fn override_key(host: Platform, id: &str) -> String {
    format!("match:{}:{id}", host.name())
}

async fn pair_twitch(app: &Shared, id: &str) -> Result<(), String> {
    let info = api::twitch_video(id).await?;
    let vod = info.vod.clone();
    {
        let mut a = app.borrow_mut();
        a.streamer = info.owner.clone();
        a.add_vods(vec![vod.clone()]);
    }
    let (chosen, known) = {
        let a = app.borrow();
        (a.saved.get(&override_key(Platform::Twitch, id)).cloned(), a.saved.get(&format!("youtube-of:{}", info.owner)).cloned())
    };
    let mut found = vec![];
    if let Some(yt) = chosen {
        found.push(api::youtube_video(&yt).await.map_err(|e| format!("The linked video cannot be used: {e}."))?);
    } else {
        let mut tried: Vec<String> = vec![];
        // The remembered channel, then links on the Twitch profile, then the same name on YouTube.
        let links = info.youtube_links.iter().cloned().chain([format!("https://www.youtube.com/@{}", info.owner)]);
        for source in known.map(Ok).into_iter().chain(links.map(Err)) {
            let channel = match source {
                Ok(c) => Some(c),
                Err(url) => api::youtube_channel(&url).await,
            };
            let Some(c) = channel.filter(|c| !tried.contains(c)) else { continue };
            found = api::matching_youtube(&c, &vod).await;
            tried.push(c);
            if !found.is_empty() {
                break;
            }
        }
    }
    let Some(first) = found.first().cloned() else { return Ok(()) };
    {
        let mut a = app.borrow_mut();
        a.unsure = found.iter().any(|f| f.edited);
        if !first.channel.is_empty() {
            a.remember(format!("youtube-of:{}", info.owner), first.channel.clone());
            a.remember(format!("twitch-of:{}", first.channel), info.owner.clone());
        }
        a.add_vods(found.into_iter().map(|f| f.vod).collect());
    }
    // The stream may continue in other Twitch VODs.
    let parts = api::twitch_videos(&info.owner).await.into_iter().filter(|v| link::same_stream(v, &first.vod)).collect();
    app.borrow_mut().add_vods(parts);
    Ok(())
}

async fn pair_youtube(app: &Shared, id: &str) -> Result<(), String> {
    let info = api::youtube_video(id).await?;
    {
        let mut a = app.borrow_mut();
        a.streamer = info.channel.clone();
        a.unsure = info.edited;
        a.add_vods(vec![info.vod.clone()]);
    }
    let (chosen, known) = {
        let a = app.borrow();
        (a.saved.get(&override_key(Platform::YouTube, id)).cloned(), a.saved.get(&format!("twitch-of:{}", info.channel)).cloned())
    };
    let (mut login, mut parts) = (String::new(), vec![]);
    if let Some(tw) = chosen {
        let t = api::twitch_video(&tw).await.map_err(|e| format!("The linked VOD cannot be used: {e}."))?;
        parts = api::twitch_videos(&t.owner)
            .await
            .into_iter()
            .filter(|v| v.id != t.vod.id && link::same_stream(v, &info.vod))
            .collect();
        parts.push(t.vod);
        login = t.owner;
    } else {
        for name in known.into_iter().chain(link::twitch_guesses(&info.author, &info.description)) {
            parts = api::twitch_videos(&name).await.into_iter().filter(|v| link::same_stream(v, &info.vod)).collect();
            if !parts.is_empty() {
                login = name;
                break;
            }
        }
    }
    if parts.is_empty() {
        return Ok(());
    }
    let mut a = app.borrow_mut();
    a.streamer = login.clone();
    a.remember(format!("twitch-of:{}", info.channel), login.clone());
    a.remember(format!("youtube-of:{login}"), info.channel);
    a.add_vods(parts);
    Ok(())
}

async fn load_emotes(app: Shared) {
    let user = {
        let a = app.borrow();
        if !a.settings.emotes || !a.emotes.is_empty() {
            return;
        }
        a.emotes_for.clone().unwrap_or_default()
    };
    let urls = emotes::urls(&user);
    let answers = api::join(urls.iter().map(|u| browser::fetch(u, None, None)).collect()).await;
    let mut a = app.borrow_mut();
    for j in answers.into_iter().flatten() {
        emotes::add(&mut a.emotes, &j);
    }
    a.redraw();
}

// ---- buttons and settings ----------------------------------------------------------------------

fn on(id: &str, event: &str, app: &Shared, f: impl Fn(&Shared, web_sys::Event) + 'static) {
    let app = app.clone();
    let c = Closure::<dyn Fn(web_sys::Event)>::new(move |e| f(&app, e));
    let _ = el(id).add_event_listener_with_callback(event, c.as_ref().unchecked_ref());
    c.forget(); // lives as long as the page
}

fn value(id: &str) -> String {
    el(id).unchecked_into::<HtmlSelectElement>().value()
}
fn checked(id: &str) -> bool {
    el(id).unchecked_into::<HtmlInputElement>().checked()
}

fn go(app: &Shared, site: Platform) {
    let cmds = {
        let a = &mut *app.borrow_mut();
        a.switcher.request(site, a.host, &a.b, now())
    };
    let app = app.clone();
    spawn_local(async move { send(&app, cmds).await });
}

fn nudge(app: &Shared, by: i64) {
    let mut a = app.borrow_mut();
    a.b.nudge += by;
    let (key, n) = (format!("nudge:{}", a.streamer), a.b.nudge.to_string());
    a.remember(key, n);
    a.show_settings();
}

fn wire(app: &Shared) {
    for (id, site) in [("to-twitch", Platform::Twitch), ("to-youtube", Platform::YouTube)] {
        on(id, "click", app, move |app, _| go(app, site));
        // Start loading when the pointer arrives, so the click is quicker.
        on(id, "pointerenter", app, move |app, _| {
            let cmds = {
                let a = &mut *app.borrow_mut();
                if site == a.host { vec![] } else { a.switcher.hint(a.host, &a.b, now()) }
            };
            let app = app.clone();
            spawn_local(async move { send(&app, cmds).await });
        });
    }
    on("gear", "click", app, |_, _| {
        let s = el("settings");
        s.set_hidden(!s.hidden());
        let _ = el("gear").set_attribute("aria-expanded", if s.hidden() { "false" } else { "true" });
    });
    on("filter", "change", app, |app, _| app.borrow_mut().change_settings(|s| s.filter = value("filter")));
    on("auto", "change", app, |app, _| {
        app.borrow_mut().change_settings(|s| {
            s.auto = match value("auto").as_str() {
                "ask" => AutoMode::Ask,
                "off" => AutoMode::Off,
                _ => AutoMode::Auto,
            }
        })
    });
    on("times", "change", app, |app, _| app.borrow_mut().change_settings(|s| s.times = checked("times")));
    on("emotes", "change", app, |app, _| {
        app.borrow_mut().change_settings(|s| s.emotes = checked("emotes"));
        spawn_local(load_emotes(app.clone()));
    });
    on("less", "click", app, |app, _| nudge(app, -500));
    on("more", "click", app, |app, _| nudge(app, 500));
    on("hide", "click", app, |app, _| {
        let app = app.clone();
        spawn_local(async move {
            let _ = background::<bool>(&json!({"op":"run","cmds":[{"cmd":"hide"}]})).await;
            drop(app);
        });
    });
    on("pair", "submit", app, |app, e| {
        e.prevent_default();
        let text = el("link").unchecked_into::<HtmlInputElement>().value();
        {
            let mut a = app.borrow_mut();
            let (key, want) = (override_key(a.host, &a.host_id), a.host.other());
            if text.trim().is_empty() {
                a.saved.remove(&key);
                save(key, None);
            } else if let Some((_, id)) = link::parse_vod_link(&text).filter(|(p, _)| *p == want) {
                a.remember(key, id);
            } else {
                a.note = format!("That is not a link to a {} VOD.", want.name());
                a.show_state();
                return;
            }
        }
        spawn_local(pair(app.clone()));
    });
    on("banner-go", "click", app, |app, _| {
        let link = app.borrow().switcher.problem.as_ref().and_then(|p| p.1.clone());
        match link {
            Some(url) => {
                let app = app.clone();
                spawn_local(async move { send(&app, vec![Cmd::Open { url }]).await });
            }
            None => go(app, Platform::YouTube),
        }
    });
    on("banner-close", "click", app, |app, _| {
        let mut a = app.borrow_mut();
        a.switcher.problem = None;
        a.show_state();
    });
    on("log", "scroll", app, |app, _| {
        let l = el("log");
        // Drawing may hold the app while it scrolls; then there is nothing to learn.
        if let Ok(mut a) = app.try_borrow_mut() {
            a.follow = l.scroll_height() - l.scroll_top() - l.client_height() < 60;
            el("bottom").set_hidden(a.follow);
        }
    });
    on("bottom", "click", app, |app, _| {
        app.borrow_mut().follow = true;
        let l = el("log");
        l.set_scroll_top(l.scroll_height());
        el("bottom").set_hidden(true);
    });
}
