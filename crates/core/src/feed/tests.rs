use super::*;
use Platform::*;
use proptest::prelude::*;

/// A pretend site that pages its chat the way the real ones do (as seen in January 2027).
struct Site {
    b: Broadcast,
    /// Where in each VOD its messages are, oldest first.
    chat: BTreeMap<String, Vec<Pos>>,
    requests: usize,
}

impl Site {
    /// One message every `gap` ms in every VOD.
    fn steady(vods: Vec<Vod>, gap: i64) -> Self {
        let chat = vods.iter().map(|v| (v.id.clone(), (0..v.len / gap).map(|i| Pos(i * gap)).collect())).collect();
        Self { b: Broadcast { vods, nudge: 0 }, chat, requests: 0 }
    }
    fn page(&self, vod: &Vod, pos: Pos) -> Page {
        let chat = &self.chat[&vod.id];
        // Twitch knows whole seconds only; both begin a little before the asked position.
        let (unit, before, size) = if vod.platform == Twitch { (1_000, 14, 59) } else { (1, 49, 99) };
        let first = chat.partition_point(|p| p.0 / unit < pos.0 / unit).saturating_sub(before);
        let some = &chat[first..chat.len().min(first + size)];
        let seen = |p: Option<&Pos>| Pos(p.map_or(0, |p| p.0 / unit * unit));
        Page {
            lo: seen(some.first()),
            hi: seen(some.last()),
            more: vod.platform == YouTube || first + size < chat.len(),
            start: some.first().map(|_| vod.start),
            msgs: some.iter().map(|p| msg(vod.platform, vod.clock(*p))).collect(),
        }
    }
    /// Lets the feed load all it wants for this moment.
    fn fill(&mut self, f: &mut Feed, s: &mut Store, clock: Clock) {
        let mut now = Now(0);
        for _ in 0..200 {
            let Some(r) = f.plan(&self.b, s, clock, now, &[]) else {
                if f.retry_at <= now {
                    return;
                }
                now = f.retry_at;
                continue;
            };
            let v = self.b.get(r.platform, &r.vod).unwrap().clone();
            let pages = r.positions.iter().map(|p| self.page(&v, *p)).collect();
            f.apply(&r, pages, &mut self.b, s, now);
            self.requests += 1;
        }
        panic!("never finishes: {f:?}");
    }
    /// The stretch the feed calls loaded must hold every message there is.
    fn complete(&self, f: &Feed, s: &Store) -> Result<(), String> {
        let got: Vec<Clock> = s.between(f.from - 1, f.to).filter(|m| m.platform == f.platform).map(|m| m.clock).collect();
        let vods = self.b.vods.iter().filter(|v| v.platform == f.platform);
        let all = vods.flat_map(|v| self.chat[&v.id].iter().map(|p| v.clock(*p)));
        match all.filter(|c| (f.from..=f.to).contains(c)).find(|c| got.binary_search(c).is_err()) {
            Some(c) => Err(format!("the message at {c:?} is missing: {f:?}")),
            None => Ok(()),
        }
    }
}

fn msg(platform: Platform, clock: Clock) -> ChatMsg {
    ChatMsg {
        clock,
        platform,
        id: clock.0.to_string(),
        author: String::new(),
        color: None,
        badges: vec![],
        body: vec![],
        kind: Kind::Normal,
    }
}

/// Plain numbers are easier to read and compare here.
fn clocks(s: &Store, after: i64, until: i64) -> Vec<i64> {
    s.between(Clock(after), Clock(until)).map(|m| m.clock.0).collect()
}

#[test]
fn no_holes_at_any_steady_speed() {
    for (platform, gap) in [(Twitch, 90_000), (Twitch, 2_000), (Twitch, 170), (Twitch, 40), (YouTube, 20_000), (YouTube, 300)] {
        let mut site = Site::steady(vec![vod(platform, "1", 0, 7200)], gap);
        let (mut f, mut s) = (Feed::new(platform), Store::default());
        for clock in [Clock(600_000), Clock(640_000)] {
            site.fill(&mut f, &mut s, clock);
            assert!(f.from <= Clock(570_000) && f.to >= clock + 60_000, "{f:?}");
            assert_eq!(site.complete(&f, &s), Ok(()), "{platform:?}, one every {gap} ms");
        }
        assert!(site.requests <= 30, "{platform:?}, one every {gap} ms: {} requests", site.requests);
    }
}

#[test]
fn too_fast_chat_still_moves_forward() {
    let mut site = Site::steady(vec![vod(Twitch, "1", 0, 7200)], 10);
    let (mut f, mut s) = (Feed::new(Twitch), Store::default());
    site.fill(&mut f, &mut s, Clock(600_000));
    assert!(f.to >= Clock(660_000));
    // Twitch never sends more than some of each second.
    for second in 570..660 {
        assert!(clocks(&s, second * 1_000 - 1, second * 1_000 + 999).len() >= 45, "{second}");
    }
}

#[test]
fn quiet_chat_needs_few_requests() {
    for platform in [Twitch, YouTube] {
        let mut site = Site::steady(vec![vod(platform, "1", 0, 7200)], 1_000_000);
        let (mut f, mut s) = (Feed::new(platform), Store::default());
        site.fill(&mut f, &mut s, Clock(600_000));
        assert!(site.requests <= 12, "{platform:?}: {} requests", site.requests);
        // After the last message, too.
        site.requests = 0;
        site.fill(&mut f, &mut s, Clock(7_100_000));
        assert!(site.requests <= 12, "{platform:?}: {} requests", site.requests);
    }
}

#[test]
fn crosses_from_one_part_to_the_next() {
    let mut site = Site::steady(vec![vod(Twitch, "2", 620, 600), vod(Twitch, "1", 0, 600)], 1_000);
    let (mut f, mut s) = (Feed::new(Twitch), Store::default());
    site.fill(&mut f, &mut s, Clock(590_000));
    assert_eq!(clocks(&s, 597_000, 622_000), [598_000, 599_000, 620_000, 621_000, 622_000]);
    assert_eq!(site.complete(&f, &s), Ok(()));
}

#[test]
fn skips_videos_without_chat() {
    let b = Broadcast { vods: vec![vod(YouTube, "a", 0, 600), vod(YouTube, "b", 600, 600)], nudge: 0 };
    let (mut f, mut s) = (Feed::new(YouTube), Store::default());
    let r = f.plan(&b, &mut s, Clock(590_000), Now(0), &["a".into()]).unwrap();
    assert_eq!((r.vod.as_str(), &r.positions[..]), ("b", &[Pos(0)][..]));
    let mut f = Feed::new(YouTube);
    assert_eq!(f.plan(&b, &mut s, Clock(590_000), Now(0), &["a".into(), "b".into()]), None);
    assert_eq!(f.to, Clock(650_000), "nothing to wait for");
}

#[test]
fn asks_for_several_positions_only_where_allowed() {
    for (platform, count) in [(Twitch, 8), (YouTube, 1)] {
        let b = Broadcast { vods: vec![vod(platform, "1", 0, 7200)], nudge: 0 };
        let r = Feed::new(platform).plan(&b, &mut Store::default(), Clock(600_000), Now(0), &[]).unwrap();
        assert_eq!((r.positions[0], r.positions.len()), (Pos(570_000), count));
    }
    // Just enough to reach a minute ahead, going by how much fitted into one page before.
    let b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
    let mut f = Feed { span: 40_000, ..Feed::new(Twitch) };
    let r = f.plan(&b, &mut Store::default(), Clock(600_000), Now(0), &[]).unwrap();
    assert_eq!(r.positions, [570_000, 598_000, 626_000, 654_000].map(Pos));
    // Never past the end of the video: Twitch answers the whole request with an error.
    let b = Broadcast { vods: vec![vod(Twitch, "1", 0, 600)], nudge: 0 };
    let r = Feed::new(Twitch).plan(&b, &mut Store::default(), Clock(620_000), Now(0), &[]).unwrap();
    assert_eq!(r.positions, [590_000, 597_000].map(Pos));
}

#[test]
fn jumping_discards_late_answers() {
    let mut site = Site::steady(vec![vod(YouTube, "y", 0, 9000)], 1_000);
    let (mut f, mut s) = (Feed::new(YouTube), Store::default());
    let old = f.plan(&site.b, &mut s, Clock(100_000), Now(0), &[]).unwrap();
    assert_eq!(f.plan(&site.b, &mut s, Clock(100_000), Now(0), &[]), None, "one at a time");
    let new = f.plan(&site.b, &mut s, Clock(5_000_000), Now(0), &[]).unwrap();
    let v = site.b.vods[0].clone();
    f.apply(&old, vec![site.page(&v, Pos(70_000))], &mut site.b, &mut s, Now(0));
    f.fail(&old, "x".into(), Now(0));
    f.fail(&old, "x".into(), Now(0));
    assert!(clocks(&s, 0, 9_000_000).is_empty() && f.error.is_none());
    f.apply(&new, vec![site.page(&v, new.positions[0])], &mut site.b, &mut s, Now(0));
    assert!(!clocks(&s, 0, 9_000_000).is_empty());
}

#[test]
fn starts_over_when_told_to_or_when_far_away() {
    let mut site = Site::steady(vec![vod(Twitch, "1", 0, 7200)], 1_000);
    let (mut f, mut s) = (Feed::new(Twitch), Store::default());
    s.add(vec![msg(YouTube, Clock(1))]);
    site.fill(&mut f, &mut s, Clock(600_000));
    let loaded = (f.from, f.to);
    // A little way ahead or back: carry on from what there is.
    site.fill(&mut f, &mut s, loaded.1 + 40_000);
    assert_eq!(f.from, loaded.0);
    site.fill(&mut f, &mut s, loaded.0);
    assert_eq!(f.from, loaded.0);
    for clock in [f.from - 1, Clock(3_000_000)] {
        site.fill(&mut f, &mut s, clock);
        assert_eq!(f.from, clock - 30_000);
        assert_eq!(clocks(&s, 1, 9_000_000)[0], (f.from.0 - 14_000).div_euclid(1_000) * 1_000, "the old messages are gone");
    }
    f.restart();
    assert!(drawable(&[f], Clock(3_000_000)) == (Clock(3_000_000), Clock(3_000_000)));
    assert_eq!(clocks(&s, 0, 1), [1], "the other chat is left alone");
}

#[test]
fn forgets_chat_from_long_ago() {
    let mut site = Site::steady(vec![vod(Twitch, "1", 0, 7200)], 1_000);
    let (mut f, mut s) = (Feed::new(Twitch), Store::default());
    s.add(vec![msg(YouTube, Clock(1))]);
    for clock in (600..=1_770).map(|t| Clock(t * 1_000)) {
        site.fill(&mut f, &mut s, clock);
    }
    assert_eq!(f.from, Clock(570_000), "twenty minutes are kept");
    for clock in (1_771..1_850).map(|t| Clock(t * 1_000)) {
        site.fill(&mut f, &mut s, clock);
    }
    assert!((1_171_000..1_250_000).contains(&f.from.0), "then only the last ten, not from {:?}", f.from);
    assert_eq!(clocks(&s, 0, f.from.0), [1, f.from.0]);
}

/// The heart of the sync: where a video starts is read off its chat.
#[test]
fn chat_corrects_the_start_of_the_video() {
    let answer = |source, known, seen: Option<i64>| {
        let mut b = Broadcast { vods: vec![Vod { start: Clock(known), source, ..vod(YouTube, "y", 0, 9_000) }], nudge: 0 };
        let (mut f, mut s) = (Feed::new(YouTube), Store::default());
        let r = f.plan(&b, &mut s, Clock(1_000_000), Now(0), &[]).unwrap();
        f.apply(&r, vec![Page { start: seen.map(Clock), ..Page::default() }], &mut b, &mut s, Now(0));
        (b.vods[0].start.0, b.vods[0].source)
    };
    use StartSource::*;
    assert_eq!(answer(Metadata, 0, Some(30_000)), (30_000, Chat), "better than the first guess, however far off");
    assert_eq!(answer(Chat, 0, Some(900)), (900, Chat), "small corrections are followed");
    assert_eq!(answer(Chat, 0, Some(-4_999)), (-4_999, Chat));
    assert_eq!(answer(Chat, 0, Some(5_000)), (0, Chat), "wild ones are not");
    assert_eq!(answer(Chat, 90_000, Some(90_900)), (90_900, Chat));
    assert_eq!(answer(Metadata, 0, None), (0, Metadata));
}

#[test]
fn failures_back_off_and_do_not_block_the_other_chat() {
    let b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
    let (mut f, mut s) = (Feed::new(Twitch), Store::default());
    let mut now = Now(0);
    for wait in [2_000, 4_000, 8_000, 16_000, 32_000, 32_000] {
        let r = f.plan(&b, &mut s, Clock(600_000), now, &[]).unwrap();
        f.fail(&r, "x".into(), now);
        assert_eq!(f.error.is_some(), wait > 2_000, "one hiccup is not worth reporting");
        assert_eq!(f.plan(&b, &mut s, Clock(600_000), now + wait - 1, &[]), None);
        now = now + wait;
    }
    let mut y = Feed::new(YouTube);
    y.plan(&b, &mut s, Clock(600_000), Now(0), &[]);
    let mut feeds = [f, y];
    let drawn = |feeds: &[Feed]| drawable(feeds, Clock(600_000));
    assert_eq!(drawn(&feeds), (Clock(570_000), Clock(600_000)));
    // Once it works again, it counts again.
    let r = feeds[0].plan(&b, &mut s, Clock(600_000), now, &[]).unwrap();
    let msgs = vec![msg(Twitch, Clock(580_000))];
    let page = Page { msgs, lo: Pos(560_000), hi: Pos(580_000), more: true, ..Page::default() };
    feeds[0].apply(&r, vec![page], &mut b.clone(), &mut s, now);
    assert!(feeds[0].error.is_none());
    assert_eq!(drawn(&feeds), (Clock(570_000), Clock(580_000)));
}

/// Asked too often, Twitch sends empty pages for some seconds, without calling it an error.
#[test]
fn an_empty_twitch_page_is_not_silence() {
    let mut b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
    let mut s = Store::default();
    // Sends empty pages until the loader gives up asking. Returns how long that took.
    let mut wait = |f: &mut Feed, b: &mut Broadcast| {
        (0..20).map(|i| Now(i * 1_000)).find(|now| {
            let r = f.plan(b, &mut s, Clock(600_000), *now, &[]);
            if let Some(r) = r {
                f.apply(&r, vec![Page::default(); r.positions.len()], b, &mut s, *now);
            }
            f.to == b.vods[0].end()
        })
    };
    b.vods[0].source = StartSource::Metadata;
    let mut f = Feed::new(Twitch);
    assert_eq!(wait(&mut f, &mut b), Some(Now(14_000)), "perhaps nobody ever wrote anything");
    assert!(f.error.is_none());
    // This one has shown messages before.
    b.vods[0].source = StartSource::Chat;
    let mut f = Feed::new(Twitch);
    assert_eq!(wait(&mut f, &mut b), None);
    assert_eq!((f.to, f.error.as_deref()), (Clock(570_000), Some("no messages came")));
    // On YouTube, an empty page is just that.
    let mut y = Broadcast { vods: vec![vod(YouTube, "1", 0, 7200)], nudge: 0 };
    let mut f = Feed::new(YouTube);
    let r = f.plan(&y, &mut Store::default(), Clock(600_000), Now(0), &[]).unwrap();
    f.apply(&r, vec![Page { more: true, ..Page::default() }], &mut y, &mut Store::default(), Now(0));
    assert_eq!((f.to, f.error), (Clock(580_000), None));
}

#[test]
fn messages_come_out_in_order_and_once() {
    let mut s = Store::default();
    let msgs = |of: &[(Platform, i64)]| of.iter().map(|(p, c)| msg(*p, Clock(*c))).collect();
    s.add(msgs(&[(YouTube, 5), (Twitch, 7), (Twitch, 5)]));
    s.add(msgs(&[(Twitch, 5), (Twitch, 3), (YouTube, 8)]));
    let all: Vec<_> = s.between(Clock(3), Clock(7)).map(|m| (m.clock.0, m.platform)).collect();
    assert_eq!(all, [(5, Twitch), (5, YouTube), (7, Twitch)]);
    assert!(clocks(&s, 7, 7).is_empty());
    assert!(clocks(&s, 9, 2).is_empty());
}

proptest! {
    // A failure is found at once, but making the example smaller could take minutes.
    #![proptest_config(ProptestConfig { max_shrink_time: 3_000, ..ProptestConfig::default() })]

    /// Chat comes in bursts and lulls. However it does, and however the user moves around, no message
    /// may be missing from the stretch that counts as loaded.
    #[test]
    fn no_holes_in_uneven_chat(
        platform in prop_oneof![Just(Twitch), Just(YouTube)],
        // (how long, time between messages); Twitch cannot serve more than 45 in one second.
        pace in prop::collection::vec((1i64..120_000, 25i64..3_000), 1..40),
        split in 300i64..1_500,
        moves in prop::collection::vec(prop_oneof![9 => 0i64..30_000, 1 => -900_000i64..900_000], 1..25),
    ) {
        let parts = vec![vod(platform, "1", 0, split), vod(platform, "2", split + 20, 1_800)];
        let mut all = vec![];
        let (mut t, mut pace) = (0, pace.into_iter().cycle());
        while t < (split + 1_820) * 1_000 {
            let (long, gap) = pace.next().unwrap();
            all.extend((0..long / gap).map(|i| Clock(t + i * gap)));
            t += long;
        }
        let of = |v: &Vod| all.iter().map(|c| v.pos(*c)).filter(|p| v.contains(*p)).collect();
        let chat = parts.iter().map(|v| (v.id.clone(), of(v))).collect();
        let mut site = Site { b: Broadcast { vods: parts, nudge: 0 }, chat, requests: 0 };
        let (mut f, mut s) = (Feed::new(platform), Store::default());
        let mut clock = Clock(100_000);
        for m in moves {
            clock = (clock + m).clamp(Clock(0), Clock((split + 1_800) * 1_000));
            site.fill(&mut f, &mut s, clock);
            prop_assert!(f.from <= clock && f.to >= clock + AHEAD);
            prop_assert_eq!(site.complete(&f, &s), Ok(()), "at {:?}", clock);
        }
    }
}
