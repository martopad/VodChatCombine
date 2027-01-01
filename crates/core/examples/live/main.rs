//! Tries the sync on the real sites, without a browser. Fails if a site has changed its answers:
//!
//!     cargo run -p vcc-core --example live -- https://www.twitch.tv/videos/123 7200
//!     cargo run -p vcc-core --example live -- cohhcarnage
//!
//! The second takes the latest VOD of a streamer on Twitch. Without a position, both look at the middle.
//! Given a file name as well, it saves the answers for the tests, with everything personal taken out.
#[path = "../../tests/sites/drive.rs"]
mod drive;
mod record;

use drive::{load_chat, now_or_never};
use serde_json::Value;
use std::{
    cell::RefCell,
    io::Write,
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};
use vcc_core::{api::*, feed::*, pair::*, *};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: live <link to a VOD, or a name on Twitch> [position in seconds] [file to save the answers in]";
    let what = args.first().ok_or(usage)?;
    let now = Now(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(|e| e.to_string())?.as_millis() as i64);
    let net = Curl::default();
    let (site, id) = match link::parse_vod_link(what) {
        Some(link) => link,
        None => (Platform::Twitch, latest(&net, what, now)?),
    };
    let page = now_or_never(Watching::open(&net, site, &id))?;
    let pos = match args.get(1) {
        Some(s) => Pos::from_secs(s.parse().map_err(|_| usage)?),
        None => Pos(page.vod().time.len / 2),
    };
    let found = now_or_never(find(&net, &page, None, None, now))?.ok_or("found no matching VOD on the other site")?;

    let mut b = Broadcast { vods: vec![page.vod().clone()], nudge: 0 };
    b.vods.extend(found.vods.into_iter().filter(|v| v.id != id));
    for v in &b.vods {
        println!("{} {}: {}", v.platform.name(), time::hms(v.time.len), v.url(Pos(0)));
    }
    let show = |b: &Broadcast, from: &str| {
        let there = b.clock(site, &id, pos).and_then(|c| b.locate(site.other(), c));
        let (_, there) = there.ok_or("the other site has no video of this place")?;
        let further = (there - pos) as f64 / 1000.;
        println!("{} here is {} there, going by {from}: {further:+.3} s", time::hms(pos.0), time::hms(there.0));
        Ok::<_, String>(())
    };
    show(&b, "the times the sites give")?;
    let mut store = Store::default();
    for p in [Platform::Twitch, Platform::YouTube] {
        let clock = b.clock(site, &id, pos).ok_or(usage)?;
        let pause = |ms: i64| std::thread::sleep(Duration::from_millis(ms.unsigned_abs()));
        now_or_never(load_chat(&net, &mut Feed::new(p), &mut b, &mut store, clock, pause))?;
        let readable = |m: &&ChatMsg| m.platform == p && !m.author.is_empty() && !m.body.is_empty();
        let all = store.between(Clock(0), now.ago(0)).filter(readable).count();
        println!("{}: {all} chat messages", p.name());
        if all == 0 {
            return Err(format!("no chat from {}", p.name()));
        }
    }
    show(&b, "chat")?;
    let youtube = b.clock(site, &id, pos).and_then(|c| b.locate(Platform::YouTube, c));
    if youtube.is_some_and(|(v, at)| v.time.doubtful(at)) {
        return Err("YouTube's chat does not fit the times of the video".into());
    }
    match args.get(2) {
        Some(file) => {
            std::fs::write(file, record::record(&net.seen.borrow(), &found.twitch_name, now)).map_err(|e| e.to_string())
        }
        None => Ok(()),
    }
}

/// The latest VOD of a streamer that ended a day ago or more. YouTube needs some time to show the chat.
fn latest(net: &Curl, streamer: &str, now: Now) -> Result<String, String> {
    const HOUR: i64 = 3_600_000;
    let vods = now_or_never(twitch_videos(net, streamer));
    let vod = vods.into_iter().find(|v| v.end() < now.ago(24 * HOUR) && v.time.len > HOUR);
    Ok(vod.ok_or("found no VOD of this streamer on Twitch")?.id)
}

/// Sends requests with curl, and remembers the answers.
#[derive(Default)]
struct Curl {
    seen: RefCell<Vec<(Ask, Value)>>,
}

impl Net for Curl {
    async fn ask(&self, ask: Ask) -> Result<Value, String> {
        let mut c = Command::new("curl");
        c.args(["--silent", "--fail", "--max-time", "15", "--header", "Content-Type: application/json"]);
        if let Some(id) = ask.client_id {
            c.args(["--header", &format!("Client-ID: {id}")]);
        }
        if ask.body.is_some() {
            c.args(["--data-binary", "@-"]);
        }
        let mut run = c.arg(&ask.url).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("curl: {e}"))?;
        if let (Some(mut i), Some(b)) = (run.stdin.take(), &ask.body) {
            i.write_all(b.to_string().as_bytes()).map_err(|e| e.to_string())?;
        }
        let out = run.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("curl stopped with {}", out.status));
        }
        let j: Value = serde_json::from_slice(&out.stdout).map_err(|_| "unreadable answer")?;
        self.seen.borrow_mut().push((ask, j.clone()));
        Ok(j)
    }
}
