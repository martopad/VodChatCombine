use super::*;
use Platform::*;
use proptest::{option, prelude::*};

/// How often the players are checked. No time limit in the code is a multiple of it, as in real life.
const STEP: i64 = 70;
/// Long enough for any switch to finish or fail.
const LONG: i64 = 14_000;

/// A pretend player that loads, seeks, shows adverts and stumbles like the real ones.
#[derive(Clone, Debug)]
struct Fake {
    p: PlayerState,
    /// Its page is still opening until then: it reports nothing and hears nothing.
    opens: Now,
    /// Cannot play until then, and ignores being told to.
    loads: Now,
    /// Seeking until then.
    seeks: Now,
    /// A seek it has yet to notice: where to, when, and until when it will take.
    jump: Option<(f64, Now, Now)>,
    /// Milliseconds of advert left, and the video's position under it.
    advert: i64,
    under: f64,
    /// Pauses itself after playing this much longer.
    stumble: Option<i64>,
    /// Will not play, as when Firefox blocks autoplay.
    refuses: bool,
}

impl Fake {
    fn new(site: Platform, id: &str, t: f64) -> Self {
        let p = PlayerState { site, id: id.into(), t, paused: false, ready: true, ad: false, vol: 0.6, muted: false };
        let (opens, loads, seeks) = (Now(0), Now(0), Now(0));
        Self { p, opens, loads, seeks, jump: None, advert: 0, under: 0., stumble: None, refuses: false }
    }
    fn step(&mut self, now: Now) {
        if let Some((t, _, until)) = self.jump.take_if(|(_, at, _)| now > *at) {
            *(if self.p.ad { &mut self.under } else { &mut self.p.t }) = t;
            self.seeks = until;
        }
        let ready = now > self.loads && now > self.seeks;
        let ad = self.advert > 0 && (self.p.ad || (ready && !self.p.paused));
        if ad && !self.p.ad {
            self.under = std::mem::replace(&mut self.p.t, 0.);
        } else if !ad && self.p.ad {
            self.p.t = self.under;
        }
        (self.p.ad, self.p.ready) = (ad, ad || ready);
        if !self.p.ready || self.p.paused {
            return;
        }
        self.p.t += STEP as f64 / 1000.;
        if ad {
            self.advert -= STEP;
        } else if let Some(left) = &mut self.stumble {
            *left -= STEP;
            if *left <= 0 {
                (self.p.paused, self.stumble) = (true, None);
            }
        }
    }
    /// Plays on for `lag` as if nothing happened, and then needs `takes` to play from there.
    fn seek(&mut self, t: f64, now: Now, lag: i64, takes: i64) {
        if self.p.ad {
            self.under = t;
        } else if lag > 0 {
            self.jump = Some((t, now + lag, now + lag + takes));
        } else {
            (self.p.t, self.seeks) = (t, now + takes);
        }
    }
    fn audible(&self) -> bool {
        self.p.ready && !self.p.paused && !self.p.muted
    }
}

/// The page's player, the embedded one, and a clock that moves in small steps.
struct Sim {
    now: Now,
    host: Fake,
    partner: Option<Fake>,
    /// How the next embedded player behaves. `load`: None if it never loads.
    load: Option<i64>,
    advert: i64,
    stumble: Option<i64>,
    /// How long a seek takes, and how long until the player notices it.
    seek: i64,
    lag: i64,
    shown: bool,
    /// Every command given.
    sent: Vec<Cmd>,
    opened: Option<String>,
    mode: AutoMode,
    b: Broadcast,
    s: Switcher,
}

impl Sim {
    /// Twitch runs from clock 1000 s to 4600 s and is muted from 600 s to 780 s into it;
    /// YouTube runs from clock 998 s to 3998 s.
    fn new(host: Platform, t: f64) -> Self {
        let mut tw = vod(Twitch, "t", 1000, 3600);
        tw.muted.push(Pos(600_000)..Pos(780_000));
        Self {
            now: Now(1_000_000),
            host: Fake::new(host, if host == Twitch { "t" } else { "y" }, t),
            partner: None,
            load: Some(2_500),
            advert: 0,
            stumble: None,
            seek: 0,
            lag: 0,
            shown: false,
            sent: vec![],
            opened: None,
            mode: AutoMode::Auto,
            b: Broadcast { vods: vec![tw, vod(YouTube, "y", 998, 3000)], nudge: 0 },
            s: Switcher::default(),
        }
    }
    /// As above, a while after switching to the other site.
    fn switched(host: Platform, t: f64) -> Self {
        let mut s = Self::new(host, t);
        s.run(500);
        s.ask(host.other());
        s.run(5_500);
        assert!(s.shown && s.host.p.paused && !s.partner().paused);
        s
    }
    fn run(&mut self, ms: i64) {
        for _ in 0..ms / STEP {
            self.now = self.now + STEP;
            self.host.step(self.now);
            if let Some(f) = &mut self.partner {
                f.step(self.now);
            }
            let partner = self.partner.as_ref().filter(|f| self.now > f.opens).map(|f| &f.p);
            let cmds = self.s.tick(self.now, &self.host.p, partner, &self.b, self.mode);
            self.exec(cmds);
            assert!(!(self.host.audible() && self.partner.as_ref().is_some_and(Fake::audible)), "both audible");
            assert_eq!(self.shown, self.s.active == Partner, "the picture shown is the one it thinks is shown");
        }
    }
    /// Runs until something is true; fails if that takes longer than any switch may.
    fn until(&mut self, what: &str, f: impl Fn(&Self) -> bool) {
        for _ in 0..LONG / STEP {
            if f(self) {
                return;
            }
            self.run(STEP);
        }
        panic!("never happened: {what}");
    }
    fn exec(&mut self, cmds: Vec<Cmd>) {
        for c in cmds {
            self.sent.push(c.clone());
            let (now, seek, lag) = (self.now, self.seek, self.lag);
            let (host, partner) = (&mut self.host, &mut self.partner);
            let mut with = |s: Side, f: &dyn Fn(&mut Fake)| {
                let p = if s == Host { Some(&mut *host) } else { partner.as_mut().filter(|f| now > f.opens) };
                if let Some(p) = p {
                    f(p);
                }
            };
            match c {
                Cmd::Mount { site, id, t } => {
                    let mut f = Fake::new(site, &id, t);
                    (f.p.paused, f.p.ready, f.p.muted) = (true, false, true);
                    (f.opens, f.loads) = (now + self.load.unwrap_or(1_000) / 2, self.load.map_or(Now(i64::MAX), |l| now + l));
                    (f.advert, f.stumble) = (self.advert, self.stumble);
                    (self.partner, self.shown) = (Some(f), false);
                }
                Cmd::Show { on } => self.shown = on,
                Cmd::Seek { side, t } => with(side, &|f| f.seek(t, now, lag, seek)),
                Cmd::Play { side } => with(side, &|f| f.p.paused &= f.refuses || now <= f.loads),
                Cmd::Pause { side } => with(side, &|f| f.p.paused = true),
                Cmd::Audio { side, vol, muted } => with(side, &|f| (f.p.vol, f.p.muted) = (vol, muted)),
                Cmd::Open { url } => self.opened = Some(url),
            }
        }
    }
    fn ask(&mut self, site: Platform) {
        let c = self.s.request(site, self.host.p.site, &self.b, self.now);
        self.exec(c);
    }
    fn hint(&mut self) {
        let c = self.s.hint(self.host.p.site, &self.b, self.now);
        self.exec(c);
    }
    fn partner(&self) -> &PlayerState {
        &self.partner.as_ref().expect("an embedded player").p
    }
    /// The player the user sees, if it is there.
    fn seen(&mut self) -> Option<&mut Fake> {
        if self.shown { self.partner.as_mut() } else { Some(&mut self.host) }
    }
    fn moving(&self) -> bool {
        self.s.moving_to(Twitch).is_some()
    }
    fn problem(&self) -> Option<&str> {
        self.s.problem.as_ref().map(|p| p.0.as_str())
    }
    /// How many commands like this were given.
    fn count(&self, f: impl Fn(&Cmd) -> bool) -> usize {
        self.sent.iter().filter(|c| f(c)).count()
    }
    fn mounts(&self) -> usize {
        self.count(|c| matches!(c, Cmd::Mount { .. }))
    }
    fn plays(&self) -> usize {
        self.count(|c| matches!(c, Cmd::Play { side: Partner }))
    }
    fn seeks(&self) -> usize {
        self.count(|c| matches!(c, Cmd::Seek { side: Partner, .. }))
    }
}

// ---- switching by hand -------------------------------------------------------------------------

#[test]
fn manual_switch_keeps_the_moment_and_the_volume() {
    for host in [Twitch, YouTube] {
        let mut s = Sim::new(host, 100.);
        s.run(1_000);
        s.ask(host.other());
        s.run(2_000);
        assert!(!s.shown && !s.host.p.paused, "keeps playing while the other loads");
        assert_eq!((s.s.moving_to(host), s.s.in_motion()), (Some(host.other()), true));
        s.run(3_000);
        assert_eq!((s.s.moving_to(host), s.s.in_motion()), (None, false));
        assert!(s.shown && s.host.p.paused && !s.partner().paused);
        let start = Clock(if host == Twitch { 1_000_000 } else { 998_000 });
        assert!((s.s.clock().unwrap() - (start + 106_000)).abs() < 500);
        assert_eq!((s.partner().vol, s.partner().muted), (0.6, false));
        s.run(10_000);
        s.ask(host);
        assert_eq!(s.s.moving_to(host), Some(host));
        s.run(1_500);
        assert!(!s.shown && !s.host.p.paused && s.partner().paused);
    }
}

#[test]
fn lines_up_even_when_seeking_is_slow() {
    for seek in [0, 100, 300, 400] {
        let mut s = Sim::new(Twitch, 100.);
        s.seek = seek;
        s.run(500);
        s.ask(YouTube);
        s.until("switched", |s| s.shown);
        let off = s.partner().pos() - s.host.p.pos() - 2_000;
        assert!(off.abs() <= CLOSE, "{off} ms off when seeking takes {seek} ms");
    }
}

#[test]
fn one_seek_is_enough_when_the_player_is_quick() {
    let mut s = Sim::switched(Twitch, 100.);
    s.ask(Twitch);
    s.run(30_000);
    (s.lag, s.seek) = (140, 140);
    s.sent.clear();
    s.ask(YouTube);
    s.until("switched", |s| s.shown);
    assert_eq!((s.seeks(), s.plays()), (1, 1), "{:?}", s.sent);
}

#[test]
fn a_correction_gets_time_to_work() {
    let mut s = Sim::switched(Twitch, 100.);
    s.ask(Twitch);
    s.run(30_000);
    (s.lag, s.seek) = (140, 1_500);
    s.sent.clear();
    s.ask(YouTube);
    s.until("the first seek", |s| s.seeks() == 1);
    s.seek = 140;
    s.until("switched", |s| s.shown);
    assert_eq!(s.seeks(), 2);
}

#[test]
fn settles_for_less_when_seeking_is_too_slow() {
    let mut s = Sim::new(Twitch, 100.);
    s.seek = 1_500;
    s.run(500);
    s.ask(YouTube);
    s.until("switched", |s| s.shown);
    assert_eq!((s.seeks(), s.problem()), (4, None));
}

#[test]
fn players_are_not_nagged() {
    // While it loads: once a second.
    let mut s = Sim::new(Twitch, 100.);
    s.load = None;
    s.run(500);
    s.ask(YouTube);
    s.run(10_000);
    assert!((8..=10).contains(&s.plays()), "{} times", s.plays());
    // If it stops right after the switch: twice a second, for three seconds.
    let mut s = Sim::new(Twitch, 100.);
    s.run(500);
    s.ask(YouTube);
    s.until("switched", |s| s.shown);
    s.sent.clear();
    let f = s.partner.as_mut().unwrap();
    (f.p.paused, f.refuses) = (true, true);
    s.run(400);
    assert_eq!(s.plays(), 0, "gives the last command time to work");
    s.run(6_000);
    assert!((4..=6).contains(&s.plays()), "{} times", s.plays());
}

#[test]
fn follows_a_skip_made_while_the_other_video_loads() {
    for paused in [false, true] {
        let mut s = Sim::new(Twitch, 100.);
        s.host.p.paused = paused;
        s.run(500);
        s.ask(YouTube);
        s.run(1_500);
        s.host.p.t = 300.;
        s.until("switched", |s| s.shown);
        assert!((s.partner().t - s.host.p.t - 2.).abs() < 1., "{} vs {}", s.partner().t, s.host.p.t);
        assert_eq!(s.problem(), None);
    }
}

#[test]
fn a_paused_video_stays_paused() {
    let mut s = Sim::new(Twitch, 100.);
    s.host.p.paused = true;
    s.run(500);
    s.ask(YouTube);
    s.run(6_000);
    assert!(s.shown && s.partner().paused);
    assert!((s.partner().t - 102.).abs() < 1.);
}

#[test]
fn pressing_the_current_site_cancels() {
    let mut s = Sim::new(Twitch, 100.);
    s.run(500);
    s.ask(YouTube);
    s.run(2_000);
    s.ask(Twitch);
    assert!(!s.moving());
    s.run(5_000);
    assert!(!s.shown && !s.host.p.paused && s.partner().paused);
}

#[test]
fn pointing_at_the_button_makes_the_switch_quick() {
    let mut s = Sim::new(Twitch, 100.);
    s.hint();
    assert!(s.partner.is_none(), "nothing is known about the video yet");
    s.run(500);
    s.hint();
    assert!(s.partner.is_some() && s.s.in_motion() && !s.moving());
    s.run(4_000);
    assert!(!s.shown && s.partner().paused && !s.host.p.paused && !s.s.in_motion());
    s.hint();
    s.ask(YouTube);
    s.run(700);
    assert!(s.shown);
    s.hint();
    s.run(500);
    assert_eq!(s.mounts(), 1, "loaded only once");
}

#[test]
fn nothing_to_switch_to() {
    let mut s = Sim::new(Twitch, 3_100.);
    s.run(200);
    s.ask(YouTube);
    s.run(300);
    assert_eq!(s.problem(), Some("YouTube has no video of this moment."));
    assert!(!s.shown && !s.host.p.paused);
}

#[test]
fn returning_to_another_part_opens_its_page() {
    let mut s = Sim::new(Twitch, 3_500.);
    s.b.vods = vec![vod(Twitch, "t", 0, 3600), vod(Twitch, "t2", 3610, 3600), vod(YouTube, "y", 0, 8000)];
    s.run(500);
    s.ask(YouTube);
    s.run(150_000);
    assert!(s.shown);
    s.ask(Twitch);
    s.run(500);
    assert!(s.opened.unwrap().starts_with("https://www.twitch.tv/videos/t2?t=0h0m"));
}

#[test]
fn a_reloaded_panel_picks_up_where_it_was() {
    for shown in [false, true] {
        let mut s = Sim::switched(Twitch, 100.);
        if !shown {
            s.ask(Twitch);
            s.run(1_500);
        }
        s.s = Switcher::resume("y".into(), shown);
        s.run(1_000);
        s.hint();
        let want = if shown { Twitch } else { YouTube };
        assert!((s.s.clock().unwrap() - Clock(1_107_000)).abs() < 2_000);
        s.ask(want);
        s.run(1_500);
        assert_eq!((s.shown, s.mounts(), s.problem()), (!shown, 1, None));
    }
}

// ---- muted parts -------------------------------------------------------------------------------

#[test]
fn muted_part_is_skipped_over_and_back() {
    let mut s = Sim::new(Twitch, 570.);
    s.run(9_000);
    assert!(s.partner.is_none());
    s.run(10_000);
    assert!(s.partner.is_some() && !s.shown, "loads early, out of sight");
    assert!(s.partner().paused && s.partner().muted);
    assert!((s.partner().t - 602.).abs() < 0.2, "waits where the silence begins, not at {}", s.partner().t);
    s.run(12_000);
    assert!(s.shown, "on YouTube once the sound is gone");
    assert!((597. ..600.).contains(&s.host.p.t), "left just before the silence, at {}", s.host.p.t);
    s.run(165_000);
    assert!(s.shown);
    s.run(20_000);
    assert!(!s.shown && !s.host.p.paused && s.host.p.t > 781.);
    assert_eq!(s.mounts(), 1);
}

#[test]
fn gets_ready_even_if_the_other_video_is_found_late() {
    for (opened_at, found_after) in [(570., 20_000), (585., 4_000), (590., 1_000)] {
        let mut s = Sim::new(Twitch, opened_at);
        let found = s.b.vods.pop().unwrap();
        s.run(found_after);
        s.b.vods.push(found);
        s.until("switched", |s| s.shown);
        assert!(s.host.p.t < 600., "opened at {opened_at} s, left at {} s", s.host.p.t);
    }
}

#[test]
fn a_loaded_player_is_lined_up_for_the_muted_part() {
    let mut s = Sim::switched(Twitch, 400.);
    s.ask(Twitch);
    s.run(1_500);
    s.host.p.t = 585.;
    s.run(500);
    assert!(!s.shown && (s.partner().t - 602.).abs() < 0.2, "at {}", s.partner().t);
}

#[test]
fn works_with_youtube_as_the_page() {
    let mut s = Sim::new(YouTube, 500.);
    s.run(500);
    s.ask(Twitch);
    s.run(5_000);
    assert!(s.shown);
    s.run(100_000);
    assert!(!s.shown && !s.host.p.paused, "back to YouTube for the muted part");
    s.run(190_000);
    assert!(s.shown, "and to Twitch again");
}

#[test]
fn a_short_stretch_of_sound_is_not_worth_returning_for() {
    let mut s = Sim::new(Twitch, 590.);
    s.b.vods[0].muted.push(Pos(790_000)..Pos(970_000));
    s.run(15_000);
    assert!(s.shown);
    for _ in 0..390 {
        s.run(1_000);
        assert!(s.shown || s.host.p.t > 971., "left YouTube at {}", s.partner().t);
    }
    assert!(!s.shown && s.host.p.t > 971.);
}

#[test]
fn never_leaves_the_page_by_itself() {
    // The sound comes back in a part of the stream that is on another Twitch page.
    let mut s = Sim::new(Twitch, 590.);
    s.b.vods = vec![vod(Twitch, "t", 0, 700), vod(Twitch, "t2", 700, 900), vod(YouTube, "y", 0, 3000)];
    s.b.vods[0].muted.push(Pos(600_000)..Pos(700_000));
    s.run(200_000);
    assert!(s.shown && s.opened.is_none());
}

#[test]
fn choosing_twitch_in_a_muted_part_is_respected() {
    let mut s = Sim::new(Twitch, 650.);
    s.b.vods[0].muted.push(Pos(900_000)..Pos(1_080_000));
    s.run(6_000);
    assert!(s.shown);
    s.ask(Twitch);
    s.run(30_000);
    assert!(!s.shown && !s.host.p.paused);
    s.host.p.t = 890.;
    s.run(15_000);
    assert!(s.shown, "the next muted part is a new question");
}

#[test]
fn nothing_is_loaded_for_a_part_the_user_chose_to_stay_in() {
    let mut s = Sim::new(Twitch, 650.);
    s.mode = AutoMode::Off;
    s.run(500);
    s.ask(Twitch);
    s.mode = AutoMode::Ask;
    s.run(5_000);
    assert!(s.partner.is_none());
}

#[test]
fn off_and_ask_never_switch() {
    for mode in [AutoMode::Off, AutoMode::Ask] {
        let mut s = Sim::new(Twitch, 590.);
        s.mode = mode;
        s.run(30_000);
        assert!(!s.shown);
        assert_eq!(s.partner.is_some(), mode == AutoMode::Ask, "only loads what may be wanted");
    }
}

#[test]
fn offers_the_length_of_the_silence() {
    let ask = |host, t: f64| {
        let mut s = Sim::new(host, t);
        s.mode = AutoMode::Ask;
        s.run(100);
        s
    };
    let soon = |s: &Sim| s.s.muted_soon(s.host.p.site, &s.b);
    assert_eq!(soon(&ask(Twitch, 570.)), None, "too early to mention");
    assert_eq!(soon(&ask(Twitch, 590.)), Some(180_000));
    assert_eq!(soon(&ask(Twitch, 659.93)), Some(120_000));
    assert_eq!(soon(&ask(YouTube, 650.)), None, "already has sound");
    let mut s = ask(Twitch, 650.);
    s.ask(Twitch);
    assert_eq!(soon(&s), None, "the user chose to stay");
    let mut s = ask(Twitch, 650.);
    s.b.vods.truncate(1);
    assert_eq!(soon(&s), None, "nowhere to go");
    let mut s = Sim::new(YouTube, 500.);
    s.mode = AutoMode::Ask;
    s.run(500);
    s.ask(Twitch);
    s.run(6_000);
    assert!(s.shown);
    s.partner.as_mut().unwrap().p.t = 650.;
    s.run(100);
    assert!(soon(&s).is_some(), "also when Twitch is the embedded player");
}

// ---- adverts -----------------------------------------------------------------------------------

#[test]
fn adverts_freeze_the_clock() {
    let mut s = Sim::new(Twitch, 100.);
    s.run(1_000);
    s.host.advert = 5_000;
    s.run(100);
    let before = s.s.clock();
    s.run(4_000);
    assert_eq!(s.s.clock(), before);
    s.run(3_000);
    assert!(s.s.clock() > before);
}

#[test]
fn a_switch_asked_for_during_the_opening_advert_waits_for_it() {
    let mut s = Sim::new(Twitch, 100.);
    s.host.advert = 20_000;
    s.run(500);
    assert_eq!(s.s.clock(), None);
    s.ask(YouTube);
    s.run(15_000);
    assert!(s.moving() && s.host.p.ad);
    s.run(10_000);
    assert!(s.shown && s.problem().is_none());
}

#[test]
fn an_advert_on_the_other_site_is_shown_and_then_the_moment_resumes() {
    let mut s = Sim::new(Twitch, 100.);
    (s.advert, s.load) = (8_000, Some(1_000));
    s.run(500);
    s.ask(YouTube);
    s.until("switched", |s| s.shown);
    let left = s.host.p.t;
    assert!(s.partner().ad && !s.partner().muted, "not hidden or silenced");
    // Some players carry on underneath, or start over.
    s.partner.as_mut().unwrap().under = 40.;
    s.run(7_000);
    assert!(s.partner().ad && s.host.p.paused);
    s.run(2_000);
    assert!(!s.partner().ad && (s.partner().t - left - 2.).abs() < 1.5, "{} vs {left}", s.partner().t);
}

#[test]
fn no_needless_seek_after_an_advert() {
    let mut s = Sim::new(Twitch, 100.);
    (s.advert, s.load) = (3_000, Some(1_000));
    s.run(500);
    s.ask(YouTube);
    s.until("switched", |s| s.shown);
    s.sent.clear();
    s.run(6_000);
    assert!(!s.partner().ad && s.seeks() == 0);
}

#[test]
fn a_player_that_pauses_itself_after_an_advert_is_restarted() {
    let mut s = Sim::new(YouTube, 100.);
    (s.advert, s.stumble) = (6_000, Some(300));
    s.run(500);
    s.ask(Twitch);
    s.run(15_000);
    assert!(s.shown && !s.partner().ad && !s.partner().paused);
}

#[test]
fn a_pause_some_time_after_an_advert_is_the_users() {
    let mut s = Sim::new(Twitch, 100.);
    s.advert = 2_000;
    s.run(500);
    s.ask(YouTube);
    s.until("the advert ends", |s| s.shown && !s.partner().ad);
    s.run(4_000);
    s.partner.as_mut().unwrap().p.paused = true;
    s.run(2_000);
    assert!(s.partner().paused);
}

#[test]
fn a_pause_during_an_advert_is_the_users() {
    let mut s = Sim::new(YouTube, 100.);
    s.advert = 6_000;
    s.run(500);
    s.ask(Twitch);
    s.until("switched", |s| s.shown);
    s.partner.as_mut().unwrap().p.paused = true;
    s.run(5_000);
    assert!(s.partner().paused);
    s.ask(YouTube);
    s.run(1_500);
    assert!(!s.shown && s.host.p.paused);
}

// ---- players that misbehave --------------------------------------------------------------------

#[test]
fn a_player_that_pauses_itself_after_the_switch_is_restarted() {
    let mut s = Sim::new(YouTube, 100.);
    s.run(1_000);
    s.ask(Twitch);
    s.until("switched", |s| s.shown);
    for _ in 0..3 {
        s.partner.as_mut().unwrap().p.paused = true;
        s.run(800);
        assert!(!s.partner().paused);
    }
    // Later on, a pause is the user's.
    s.run(2_000);
    s.partner.as_mut().unwrap().p.paused = true;
    s.run(3_000);
    assert!(s.partner().paused);
}

#[test]
fn the_pages_own_player_can_be_paused_at_once() {
    let mut s = Sim::switched(Twitch, 100.);
    s.ask(Twitch);
    s.until("switched back", |s| !s.shown);
    s.host.p.paused = true;
    s.run(4_000);
    assert!(s.host.p.paused);
}

#[test]
fn switching_back_from_a_player_that_paused_itself_keeps_playing() {
    let mut s = Sim::new(YouTube, 100.);
    s.run(500);
    s.ask(Twitch);
    s.until("switched", |s| s.shown);
    s.run(300);
    s.partner.as_mut().unwrap().p.paused = true;
    s.ask(YouTube);
    s.run(2_000);
    assert!(!s.shown && !s.host.p.paused);
}

#[test]
fn a_dead_partner_fails_once_with_a_link() {
    let mut s = Sim::new(Twitch, 570.);
    s.load = None;
    s.run(60_000);
    assert!(!s.shown && !s.host.p.paused, "the page's own player was never interrupted");
    assert_eq!(s.problem(), Some("The YouTube video did not start here."));
    let (_, url) = s.s.problem.take().unwrap();
    assert!(url.unwrap().contains("watch?v=y&t="));
    s.run(60_000);
    assert!(s.s.problem.is_none(), "does not keep retrying");
}

#[test]
fn trying_again_loads_a_fresh_player() {
    let mut s = Sim::new(Twitch, 100.);
    s.load = None;
    s.run(500);
    s.ask(YouTube);
    s.run(11_500);
    assert!(s.moving(), "gives it a fair chance");
    s.run(1_500);
    assert!(!s.moving() && s.problem().is_some());
    s.load = Some(1_000);
    s.ask(YouTube);
    assert_eq!(s.problem(), None);
    s.run(4_000);
    assert!(s.shown);
}

#[test]
fn preloading_stops_after_a_while() {
    let mut s = Sim::new(Twitch, 100.);
    s.load = None;
    s.run(500);
    s.hint();
    s.run(11_500);
    assert!(s.s.in_motion());
    s.run(1_500);
    assert!(!s.s.in_motion() && s.problem().is_none(), "the user never asked for it");
}

#[test]
fn survives_the_embedded_player_vanishing() {
    for (paused, vol, muted) in [(false, 0.3, false), (true, 0.6, true)] {
        let mut s = Sim::switched(Twitch, 100.);
        s.run(4_000);
        let p = &mut s.partner.as_mut().unwrap().p;
        (p.paused, p.vol, p.muted) = (paused, vol, muted);
        s.run(100);
        let left = s.s.clock().unwrap();
        s.partner = None;
        s.run(4_500);
        assert!(s.shown, "it may come back");
        s.run(1_000);
        assert!(!s.shown && s.problem() == Some("The embedded player stopped responding."));
        assert!((s.s.clock().unwrap() - left).abs() < 1_000, "at the same moment");
        assert_eq!((s.host.p.paused, s.host.p.vol, s.host.p.muted), (paused, vol, muted), "as the user had it");
        s.ask(YouTube);
        s.run(6_000);
        assert!(s.shown && s.mounts() == 2);
    }
}

#[test]
fn vanishing_while_the_page_is_stuck_in_an_advert() {
    let mut s = Sim::new(Twitch, 100.);
    s.run(500);
    s.ask(YouTube);
    s.run(1_500);
    s.host.advert = 30_000;
    s.until("switched", |s| s.shown);
    s.partner.as_mut().unwrap().p.paused = true;
    s.run(4_000);
    s.partner = None;
    s.run(6_000);
    assert!(!s.shown && s.host.p.ad);
    s.ask(YouTube);
    s.run(5_000);
    assert!(s.shown, "the moment is still known");
}

#[test]
fn vanishing_does_not_undo_the_choice_to_stay_in_a_muted_part() {
    let mut s = Sim::new(Twitch, 650.);
    s.run(6_000);
    assert!(s.shown);
    s.seek = 2_000;
    s.ask(Twitch);
    s.run(200);
    s.partner = None;
    s.run(30_000);
    assert!(!s.shown && !s.host.p.paused && !s.host.p.muted);
}

#[test]
fn a_waiting_player_that_vanished_is_loaded_again() {
    let mut s = Sim::switched(Twitch, 100.);
    s.ask(Twitch);
    s.run(2_000);
    s.partner = None;
    s.run(6_000);
    assert_eq!(s.problem(), None, "nobody was watching it");
    s.ask(YouTube);
    s.run(4_000);
    assert!(s.shown && s.mounts() == 2);
}

#[test]
fn a_covered_player_cannot_be_woken_by_a_shortcut() {
    let mut s = Sim::switched(Twitch, 100.);
    s.host.p.muted = true;
    s.host.p.paused = false;
    s.run(200);
    assert!(s.host.p.paused);
}

#[test]
fn ignores_a_frame_that_shows_another_video() {
    let mut s = Sim::switched(Twitch, 100.);
    let before = s.s.clock();
    s.partner.as_mut().unwrap().p.id = "other".into();
    s.run(3_000);
    assert_eq!(s.s.clock(), before);
}

/// player.js and background.js read these by name.
#[test]
fn commands_as_javascript_sees_them() {
    for (cmd, want) in [
        (Cmd::Mount { site: YouTube, id: "y".into(), t: 1.5 }, r#"{"cmd":"mount","site":"youtube","id":"y","t":1.5}"#),
        (Cmd::Show { on: true }, r#"{"cmd":"show","on":true}"#),
        (seek(Partner, Pos(2_500)), r#"{"cmd":"seek","side":"partner","t":2.5}"#),
        (Cmd::Play { side: Host }, r#"{"cmd":"play","side":"host"}"#),
        (Cmd::Pause { side: Host }, r#"{"cmd":"pause","side":"host"}"#),
        (Cmd::Audio { side: Host, vol: 0.5, muted: true }, r#"{"cmd":"audio","side":"host","vol":0.5,"muted":true}"#),
        (Cmd::Open { url: "u".into() }, r#"{"cmd":"open","url":"u"}"#),
    ] {
        assert_eq!(serde_json::to_string(&cmd).unwrap(), want);
    }
}

// ---- random use --------------------------------------------------------------------------------

/// Things users, sites and networks do.
#[derive(Clone, Debug)]
enum Act {
    Wait(i64),
    Ask(Platform),
    Hint,
    /// Pause or play, on the player itself.
    Press {
        pause: bool,
    },
    Skip(i32),
    Volume(u8, bool),
    Mode(AutoMode),
    Advert(i64),
    /// The page throws the embedded player away.
    Gone,
    /// How later embedded players behave.
    Next {
        load: Option<i64>,
        advert: i64,
        stumble: Option<i64>,
        seek: i64,
        lag: i64,
    },
}

fn act() -> impl Strategy<Value = Act> {
    let steps = |r: Range<i64>| r.prop_map(|n| n * STEP);
    let site = || prop_oneof![Just(Twitch), Just(YouTube)];
    prop_oneof![
        6 => steps(1..210).prop_map(Act::Wait),
        4 => site().prop_map(Act::Ask),
        1 => Just(Act::Hint),
        4 => any::<bool>().prop_map(|pause| Act::Press { pause }),
        2 => (-300..600).prop_map(Act::Skip),
        1 => (1u8..10, any::<bool>()).prop_map(|(v, m)| Act::Volume(v, m)),
        1 => prop_oneof![Just(AutoMode::Auto), Just(AutoMode::Ask), Just(AutoMode::Off)].prop_map(Act::Mode),
        1 => steps(1..440).prop_map(Act::Advert),
        1 => Just(Act::Gone),
        3 => (
            option::weighted(0.8, steps(0..155)),
            prop_oneof![Just(0), steps(1..440)],
            option::of(steps(0..14)),
            steps(0..21),
            steps(0..3),
        )
            .prop_map(|(load, advert, stumble, seek, lag)| Act::Next { load, advert, stumble, seek, lag }),
    ]
}

impl Sim {
    /// Does one thing. `left` is how the user leaves the player: playing, and its sound.
    fn act(&mut self, a: Act, left: &mut (bool, (f64, bool))) {
        let can_touch = !self.moving() && self.seen().is_some();
        match a {
            Act::Wait(ms) => self.run(ms),
            Act::Ask(site) => self.ask(site),
            Act::Hint => self.hint(),
            Act::Press { pause } if can_touch => {
                left.0 = !pause;
                // Users press again if it does not stick.
                for _ in 0..12 {
                    if let Some(f) = self.seen() {
                        (f.p.paused, f.stumble) = (pause, None);
                    }
                    self.run(700);
                }
            }
            Act::Volume(v, muted) if can_touch => {
                left.1 = (f64::from(v) / 10., muted);
                if let Some(f) = self.seen() {
                    (f.p.vol, f.p.muted) = left.1;
                }
            }
            Act::Press { .. } | Act::Volume(..) => {}
            Act::Skip(by) => {
                let (now, lag, seek) = (self.now, self.lag, self.seek);
                if let Some(f) = self.seen() {
                    let from = if f.p.ad { f.under } else { f.p.t };
                    f.seek((from + f64::from(by)).clamp(0., 2_900.), now, lag, seek);
                }
            }
            Act::Mode(m) => self.mode = m,
            Act::Advert(ms) => {
                if let Some(f) = self.seen() {
                    f.advert = ms;
                }
            }
            Act::Gone => self.partner = None,
            Act::Next { load, advert, stumble, seek, lag } => {
                (self.load, self.advert, self.stumble, self.seek, self.lag) = (load, advert, stumble, seek, lag);
            }
        }
        self.run(STEP);
    }
}

proptest! {
    /// Whatever happened, once things calm down the user sees and hears exactly one player, in the
    /// state they left it, and both buttons work.
    #[test]
    fn random_use_never_leaves_it_stuck(
        host in prop_oneof![Just(Twitch), Just(YouTube)],
        start in 0..2_500,
        opening_advert in prop_oneof![Just(0), 1i64..30_000],
        found_after in prop_oneof![Just(0), 1usize..8],
        acts in prop::collection::vec(act(), 1..25),
    ) {
        let mut s = Sim::new(host, f64::from(start));
        s.host.advert = opening_advert;
        let mut left = (true, (0.6, false));
        let mut found = Some(s.b.vods.remove(usize::from(host == Twitch)));
        s.run(300);
        for (i, a) in acts.into_iter().enumerate() {
            if i == found_after {
                s.b.vods.extend(found.take());
            }
            s.act(a, &mut left);
        }
        s.b.vods.extend(found);

        (s.load, s.advert, s.stumble, s.seek, s.mode) = (Some(1_000), 0, None, 300, AutoMode::Off);
        for f in [Some(&mut s.host), s.partner.as_mut()].into_iter().flatten() {
            f.advert = 0;
        }
        s.run(80_000);
        s.until("the last switch ends", |s| !s.moving());
        let covered = if s.shown { Some(&s.host) } else { s.partner.as_ref() };
        prop_assert!(covered.is_none_or(|f| f.p.paused), "the covered player runs: {:?}", s.s);
        let on = s.seen().expect("something to look at").p.clone();
        prop_assert_eq!((!on.paused, (on.vol, on.muted)), left, "{:?}", s.s);

        for site in [YouTube, Twitch, YouTube, Twitch] {
            // Near the ends, one site has no video.
            if !s.s.clock().is_some_and(|c| (Clock(1_010_000)..Clock(3_900_000)).contains(&c)) {
                break;
            }
            for _ in 0..2 {
                // Left with a player that never loads, it takes a second try to get a new one.
                s.ask(site);
                s.run(LONG);
                if s.seen().is_some_and(|f| f.p.site == site) {
                    break;
                }
            }
            prop_assert_eq!(s.seen().map(|f| f.p.site), Some(site), "the button works: {:?}", s.s);
        }
    }
}
