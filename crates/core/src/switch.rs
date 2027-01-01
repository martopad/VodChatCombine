//! Decides when and how to move the picture between the page's own player (the host) and the
//! other site's player embedded over it (the partner). Pure logic: states in, commands out.
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// Get the other video ready this long before a muted part.
const PRELOAD: i64 = 20_000;
/// Leave this long before a muted part, and return this long after it.
const EARLY: i64 = 2_000;
const LATE: i64 = 1_000;
const TIMEOUT: i64 = 12_000;
/// Repeat "play" this often while a player has not started.
const INSIST: i64 = 1_000;
/// A seek takes this long to show in what the player reports.
const SETTLE: i64 = 200;
/// Give up on an embedded player that has vanished.
const LOST: i64 = 5_000;
/// An embedded player may pause itself while it finishes loading. For this long after a switch,
/// start it again.
const HOLD: i64 = 3_000;
/// Good enough alignment for a switch.
const CLOSE: i64 = 350;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Host,
    Partner,
}
use Side::*;

impl Side {
    fn other(self) -> Self {
        if self == Host { Partner } else { Host }
    }
}

/// What to do about parts of a Twitch VOD that have no sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoMode {
    #[default]
    Auto,
    Ask,
    Off,
}

/// A player as reported by `player.js`. Times in seconds, as players give them.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PlayerState {
    pub site: Platform,
    pub id: String,
    pub t: f64,
    pub paused: bool,
    /// Has enough data to play right now.
    pub ready: bool,
    pub ad: bool,
    pub vol: f64,
    pub muted: bool,
}

impl PlayerState {
    pub fn pos(&self) -> i64 {
        (self.t * 1000.) as i64
    }
    fn running(&self) -> bool {
        self.ready && !self.paused
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Cmd {
    /// Load the partner player, hidden.
    Mount {
        site: Platform,
        id: String,
        t: f64,
    },
    Show {
        on: bool,
    },
    Seek {
        side: Side,
        t: f64,
    },
    Play {
        side: Side,
    },
    Pause {
        side: Side,
    },
    Audio {
        side: Side,
        vol: f64,
        muted: bool,
    },
    Open {
        url: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Phase {
    Idle,
    /// Partner is loading, silently and out of sight.
    Preloading {
        target: i64,
        since: i64,
        kicked: i64,
    },
    Preloaded,
    /// `wait`: after a seek, do not judge the player before this.
    Moving {
        to: Side,
        since: i64,
        kicked: Option<i64>,
        seeks: u8,
        wait: i64,
    },
}

#[derive(Debug)]
pub struct Switcher {
    pub active: Side,
    phase: Phase,
    mounted: Option<String>,
    /// We are on the other site only because Twitch was muted.
    automatic: bool,
    /// A muted part the user chose to stay in, or where switching failed.
    declined: Option<Range<i64>>,
    /// The muted part the waiting player is already cued up for.
    cued: Option<i64>,
    lost_since: Option<i64>,
    /// Keep the newly shown player going until this time; `next` paces the attempts.
    hold: Option<(i64, i64)>,
    clock: Option<i64>,
    /// After an advert on the newly shown player, go back to this moment.
    after_ad: Option<i64>,
    /// Message for the user, and a link that gets them there another way.
    pub problem: Option<(String, Option<String>)>,
}

impl Default for Switcher {
    fn default() -> Self {
        Self {
            active: Host,
            phase: Phase::Idle,
            mounted: None,
            automatic: false,
            declined: None,
            cued: None,
            lost_since: None,
            hold: None,
            clock: None,
            after_ad: None,
            problem: None,
        }
    }
}

impl Switcher {
    /// Picks up where an earlier panel left off, when its partner player is still there.
    pub fn resume(mounted: String, shown: bool) -> Self {
        Self { active: if shown { Partner } else { Host }, phase: Phase::Preloaded, mounted: Some(mounted), ..Self::default() }
    }
    /// True while waiting on players, when it is worth checking them more often.
    pub fn in_motion(&self) -> bool {
        matches!(self.phase, Phase::Moving { .. } | Phase::Preloading { .. })
    }
    pub fn moving_to(&self, host: Platform) -> Option<Platform> {
        match self.phase {
            Phase::Moving { to, .. } => Some(if to == Host { host } else { host.other() }),
            _ => None,
        }
    }
    /// The moment being watched. Stands still during adverts.
    pub fn clock(&self) -> Option<i64> {
        self.clock
    }

    /// The user asked for this site.
    pub fn request(&mut self, site: Platform, host: Platform, b: &Broadcast, now: i64) -> Vec<Cmd> {
        let to = if site == host { Host } else { Partner };
        self.automatic = false;
        self.problem = None;
        if site == Platform::Twitch {
            self.declined = self.muted_at(b, 0, 0).map(|(r, _)| r);
        }
        if to == self.active && !matches!(self.phase, Phase::Moving { .. }) {
            return vec![];
        }
        if to == self.active {
            self.phase = if self.mounted.is_some() { Phase::Preloaded } else { Phase::Idle };
            return vec![Cmd::Pause { side: to.other() }];
        }
        self.start(to, now);
        vec![]
    }

    /// The user looks about to ask for the other site.
    pub fn hint(&mut self, host: Platform, b: &Broadcast, now: i64) -> Vec<Cmd> {
        match self.clock {
            Some(c) if self.active == Host && self.phase == Phase::Idle => self.preload(host, b, c, now),
            _ => vec![],
        }
    }

    fn start(&mut self, to: Side, now: i64) {
        self.phase = Phase::Moving { to, since: now, kicked: None, seeks: 0, wait: 0 };
    }

    fn preload(&mut self, host: Platform, b: &Broadcast, clock: i64, now: i64) -> Vec<Cmd> {
        let Some((v, pos)) = b.locate(host.other(), clock) else { return vec![] };
        self.phase = Phase::Preloading { target: pos, since: now, kicked: 0 };
        if self.mounted.as_ref() == Some(&v.id) {
            return vec![];
        }
        self.mounted = Some(v.id.clone());
        vec![Cmd::Mount { site: v.platform, id: v.id.clone(), t: pos as f64 / 1000. }]
    }

    /// The muted Twitch part (as clock times) covering now, or starting within `ahead` ms.
    fn muted_at(&self, b: &Broadcast, ahead: i64, behind: i64) -> Option<(Range<i64>, i64)> {
        let clock = self.clock?;
        let (v, pos) = b.locate(Platform::Twitch, clock)?;
        let r = v.muted.iter().find(|r| r.start <= pos + ahead && pos - behind < r.end)?;
        Some((r.start + v.start..r.end + v.start, r.start + v.start))
    }

    /// For the "ask" setting: how long the silence ahead (or around us) lasts.
    pub fn muted_soon(&self, host: Platform, b: &Broadcast) -> Option<i64> {
        let on = if self.active == Host { host } else { host.other() };
        let (r, _) = self.muted_at(b, PRELOAD, 0).filter(|_| on == Platform::Twitch)?;
        b.locate(Platform::YouTube, self.clock?)?;
        (self.declined.as_ref() != Some(&r)).then(|| r.end - r.start.max(self.clock.unwrap_or(0)))
    }

    pub fn tick(
        &mut self,
        now: i64,
        host: &PlayerState,
        partner: Option<&PlayerState>,
        b: &Broadcast,
        mode: AutoMode,
    ) -> Vec<Cmd> {
        // Ignore a partner frame that is not the video we asked for.
        let partner = partner.filter(|p| self.mounted.as_ref() == Some(&p.id));
        let on = |s: Side| if s == Host { Some(host) } else { partner };
        let Some(cur) = on(self.active) else {
            if now - *self.lost_since.get_or_insert(now) < LOST {
                return vec![];
            }
            let back = self.clock.and_then(|c| b.locate(host.site, c)).filter(|(v, _)| v.id == host.id).map(|(_, pos)| pos);
            let clock = self.clock;
            *self = Self { clock, problem: Some(("The embedded player stopped responding.".into(), None)), ..Self::default() };
            let mut c = vec![Cmd::Show { on: false }];
            c.extend(back.map(|pos| Cmd::Seek { side: Host, t: pos as f64 / 1000. }));
            return c;
        };
        self.lost_since = None;
        if !cur.ad {
            if let Some(back_to) = self.after_ad.take() {
                let here = b.clock(cur.site, &cur.id, cur.pos());
                if let Some((_, pos)) = b.locate(cur.site, back_to).filter(|_| here.is_some_and(|h| (h - back_to).abs() > 2_000))
                {
                    return vec![Cmd::Seek { side: self.active, t: pos as f64 / 1000. }];
                }
            }
            self.clock = b.clock(cur.site, &cur.id, cur.pos()).or(self.clock);
        }
        let Some(clock) = self.clock else { return vec![] };

        match self.phase.clone() {
            Phase::Idle | Phase::Preloaded => self.settled(now, cur, on(self.active.other()), host.site, b, mode, clock),
            Phase::Preloading { target, since, kicked } => {
                // Plans change: a real switch takes over from here.
                if mode == AutoMode::Auto
                    && self.active == Host
                    && host.site == Platform::Twitch
                    && !host.paused
                    && self.muted_at(b, EARLY, 0).is_some_and(|(r, _)| self.declined.as_ref() != Some(&r))
                {
                    self.automatic = true;
                    self.start(Partner, now);
                    return vec![];
                }
                let Some(p) = partner else {
                    if now - since > TIMEOUT {
                        self.phase = Phase::Preloaded; // leave it; a real switch will report the problem
                    }
                    return vec![];
                };
                if p.running() || p.ad {
                    self.phase = Phase::Preloaded;
                    return vec![Cmd::Pause { side: Partner }, Cmd::Seek { side: Partner, t: target as f64 / 1000. }];
                }
                if now - since > TIMEOUT {
                    self.phase = Phase::Preloaded;
                } else if now - kicked > INSIST {
                    self.phase = Phase::Preloading { target, since, kicked: now };
                    return vec![Cmd::Audio { side: Partner, vol: p.vol, muted: true }, Cmd::Play { side: Partner }];
                }
                vec![]
            }
            Phase::Moving { to, since, kicked, seeks, wait } => {
                self.moving(now, (to, since, kicked, seeks, wait), cur, on(to), host, b, clock)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn settled(
        &mut self,
        now: i64,
        cur: &PlayerState,
        idle: Option<&PlayerState>,
        host: Platform,
        b: &Broadcast,
        mode: AutoMode,
        clock: i64,
    ) -> Vec<Cmd> {
        // Keyboard shortcuts can wake the covered player.
        if idle.is_some_and(|p| !p.paused && !p.ad) {
            return vec![Cmd::Pause { side: self.active.other() }];
        }
        if let Some((until, next)) = self.hold {
            if now > until {
                self.hold = None;
            } else if cur.paused && now >= next {
                self.hold = Some((until, now + INSIST / 2));
                return vec![Cmd::Play { side: self.active }];
            }
        }
        let other = self.active.other();
        if cur.site == Platform::Twitch {
            if mode == AutoMode::Off {
                return vec![];
            }
            if let Some((r, starts)) = self.muted_at(b, PRELOAD, 0) {
                if self.declined.as_ref() == Some(&r) {
                    return vec![];
                }
                if mode == AutoMode::Auto
                    && starts - clock <= EARLY
                    && !cur.paused
                    && b.locate(Platform::YouTube, clock).is_some()
                {
                    self.automatic = true;
                    self.start(other, now);
                } else if self.cued != Some(starts) {
                    self.cued = Some(starts);
                    if self.phase == Phase::Idle {
                        return self.preload(host, b, starts.max(clock), now);
                    }
                    let cue = b.locate(Platform::YouTube, starts.max(clock)).filter(|(v, _)| idle.is_some_and(|p| p.id == v.id));
                    return cue.map(|(_, pos)| Cmd::Seek { side: other, t: pos as f64 / 1000. }).into_iter().collect();
                }
            } else {
                self.declined = None;
            }
        } else if self.automatic && self.muted_at(b, PRELOAD, LATE).is_none() {
            // Sound is back. Return, unless Twitch's video of this moment is on another page.
            let there =
                b.locate(Platform::Twitch, clock).is_some_and(|(v, _)| other == Partner || idle.is_some_and(|h| h.id == v.id));
            if there {
                self.start(other, now);
            }
        }
        vec![]
    }

    #[allow(clippy::too_many_arguments)]
    fn moving(
        &mut self,
        now: i64,
        (to, since, kicked, seeks, wait): (Side, i64, Option<i64>, u8, i64),
        from: &PlayerState,
        target: Option<&PlayerState>,
        host: &PlayerState,
        b: &Broadcast,
        clock: i64,
    ) -> Vec<Cmd> {
        let site = if to == Host { host.site } else { host.site.other() };
        let Some((v, pos)) = b.locate(site, clock) else {
            return self.give_up(to, b, format!("{} has no video of this moment.", site.name()), None);
        };
        if to == Host && v.id != host.id {
            // The stream was split and we have moved into a different part.
            self.phase = Phase::Preloaded;
            return vec![Cmd::Open { url: v.url(pos) }];
        }
        if to == Partner && self.mounted.as_ref() != Some(&v.id) {
            self.mounted = Some(v.id.clone());
            return vec![Cmd::Mount { site, id: v.id.clone(), t: pos as f64 / 1000. }];
        }
        if now - since > TIMEOUT {
            return self.give_up(to, b, format!("The {} video did not start here.", site.name()), Some(v.url(pos)));
        }
        let Some(p) = target else { return vec![] };
        let seek = |lead: i64| Cmd::Seek { side: to, t: (pos + lead) as f64 / 1000. };
        let Some(last) = kicked else {
            self.phase = Phase::Moving { to, since, kicked: Some(now), seeks: 0, wait: now + SETTLE };
            return vec![Cmd::Audio { side: to, vol: from.vol, muted: true }, seek(0), Cmd::Play { side: to }];
        };
        if p.ad {
            // Show the advert rather than hiding it, then return to this moment.
            self.after_ad = Some(clock);
            return self.commit(now, to, from);
        }
        if now < wait {
            return vec![];
        }
        if p.running() {
            if (p.pos() - pos).abs() > CLOSE && seeks < 3 && !from.paused {
                self.phase = Phase::Moving { to, since, kicked, seeks: seeks + 1, wait: now + SETTLE };
                return vec![seek(100 + 50 * i64::from(seeks))];
            }
            if (p.pos() - pos).abs() < 5_000 {
                return self.commit(now, to, from);
            }
        }
        if now - last > INSIST {
            self.phase = Phase::Moving { to, since, kicked: Some(now), seeks, wait };
            return vec![Cmd::Play { side: to }];
        }
        vec![]
    }

    fn commit(&mut self, now: i64, to: Side, from: &PlayerState) -> Vec<Cmd> {
        self.active = to;
        self.hold = (!from.paused).then_some((now + HOLD, now + INSIST / 2));
        self.phase = if self.mounted.is_some() { Phase::Preloaded } else { Phase::Idle };
        let mut c = vec![
            Cmd::Pause { side: to.other() },
            Cmd::Show { on: to == Partner },
            Cmd::Audio { side: to, vol: from.vol, muted: from.muted },
        ];
        if from.paused {
            c.push(Cmd::Pause { side: to });
        }
        c
    }

    fn give_up(&mut self, to: Side, b: &Broadcast, text: String, url: Option<String>) -> Vec<Cmd> {
        // Do not keep trying for the same muted part.
        self.declined = self.muted_at(b, PRELOAD, 0).map(|(r, _)| r);
        self.phase = Phase::Preloaded;
        self.automatic = false;
        self.problem = Some((text, url));
        vec![Cmd::Pause { side: to }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    /// Two pretend players and a clock that moves in 100 ms steps.
    struct Sim {
        now: i64,
        host: PlayerState,
        partner: Option<PlayerState>,
        /// The partner needs this long after mounting before it can play; None: never.
        load: Option<i64>,
        mounted_at: i64,
        shown: bool,
        opened: Option<String>,
        mode: AutoMode,
        b: Broadcast,
        s: Switcher,
    }

    fn player(site: Platform, id: &str, t: f64) -> PlayerState {
        PlayerState { site, id: id.into(), t, paused: false, ready: true, ad: false, vol: 0.6, muted: false }
    }

    impl Sim {
        fn new(host: Platform, t: f64) -> Self {
            let mut tw = vod(Twitch, "t", 1000, 3600);
            tw.muted.push(600_000..780_000);
            let b = Broadcast { vods: vec![tw, vod(YouTube, "y", 998, 3000)], nudge: 0 };
            let id = if host == Twitch { "t" } else { "y" };
            Self {
                now: 1_000_000,
                host: player(host, id, t),
                partner: None,
                load: Some(2_500),
                mounted_at: 0,
                shown: false,
                opened: None,
                mode: AutoMode::Auto,
                b,
                s: Switcher::default(),
            }
        }
        fn run(&mut self, ms: i64) {
            for _ in 0..ms / 100 {
                self.now += 100;
                if let Some(p) = &mut self.partner {
                    p.ready = self.load.is_some_and(|l| self.now - self.mounted_at > l);
                }
                for p in [Some(&mut self.host), self.partner.as_mut()].into_iter().flatten() {
                    if p.ready && !p.paused {
                        p.t += 0.1;
                    }
                }
                let cmds = self.s.tick(self.now, &self.host, self.partner.as_ref(), &self.b, self.mode);
                self.exec(cmds);
                let audible = |p: &PlayerState| p.ready && !p.paused && !p.muted;
                assert!(!(audible(&self.host) && self.partner.as_ref().is_some_and(audible)), "both audible");
            }
        }
        fn exec(&mut self, cmds: Vec<Cmd>) {
            for c in cmds {
                let host = &mut self.host;
                let partner = &mut self.partner;
                let mut with = |s: Side, f: &mut dyn FnMut(&mut PlayerState)| {
                    if let Some(p) = if s == Host { Some(&mut *host) } else { partner.as_mut() } {
                        f(p);
                    }
                };
                match c {
                    Cmd::Mount { site, id, t } => {
                        self.mounted_at = self.now;
                        self.partner = Some(PlayerState { paused: true, ready: false, muted: true, ..player(site, &id, t) });
                    }
                    Cmd::Show { on } => self.shown = on,
                    Cmd::Seek { side, t } => with(side, &mut |p| p.t = t),
                    Cmd::Play { side } => with(side, &mut |p| p.paused = false),
                    Cmd::Pause { side } => with(side, &mut |p| p.paused = true),
                    Cmd::Audio { side, vol, muted } => with(side, &mut |p| (p.vol, p.muted) = (vol, muted)),
                    Cmd::Open { url } => self.opened = Some(url),
                }
            }
        }
        fn ask(&mut self, site: Platform) {
            let c = self.s.request(site, self.host.site, &self.b, self.now);
            self.exec(c);
        }
        fn partner(&self) -> &PlayerState {
            self.partner.as_ref().unwrap()
        }
    }

    #[test]
    fn manual_switch_keeps_the_moment_and_the_volume() {
        for host in [Twitch, YouTube] {
            let mut s = Sim::new(host, 100.);
            s.run(1_000);
            s.ask(host.other());
            s.run(2_000);
            assert!(!s.shown && !s.host.paused, "keeps playing while the other loads");
            s.run(3_000);
            assert!(s.shown && s.host.paused && !s.partner().paused);
            let shift = if host == Twitch { 2. } else { -2. };
            assert!((s.partner().t - s.host.t - shift - 0.).abs() < 5.);
            assert!((s.s.clock().unwrap() - (1_000_000 + 106_000 + if host == Twitch { 0 } else { -2_000 })).abs() < 500);
            assert_eq!((s.partner().vol, s.partner().muted), (0.6, false));
            s.run(10_000);
            s.ask(host);
            s.run(1_500);
            assert!(!s.shown && !s.host.paused && s.partner().paused);
        }
    }

    #[test]
    fn a_player_that_pauses_itself_after_the_switch_is_restarted() {
        let mut s = Sim::new(YouTube, 100.);
        s.run(1_000);
        s.ask(Twitch);
        while !s.shown {
            s.run(100);
        }
        s.partner.as_mut().unwrap().paused = true;
        s.run(1_000);
        assert!(!s.partner().paused);
        // Later on, a pause is the user's.
        s.run(4_000);
        s.partner.as_mut().unwrap().paused = true;
        s.run(3_000);
        assert!(s.partner().paused);
    }

    #[test]
    fn a_paused_video_stays_paused() {
        let mut s = Sim::new(Twitch, 100.);
        s.host.paused = true;
        s.run(500);
        s.ask(YouTube);
        s.run(6_000);
        assert!(s.shown && s.partner().paused);
        assert!((s.partner().t - 102.).abs() < 1.);
    }

    #[test]
    fn muted_part_is_skipped_over_and_back() {
        let mut s = Sim::new(Twitch, 570.);
        s.run(9_000);
        assert!(s.partner.is_none());
        s.run(10_000);
        assert!(s.partner.is_some() && !s.shown, "loads early, out of sight");
        s.run(12_000);
        assert!(s.shown, "on YouTube once the sound is gone");
        assert!(s.host.t < 600., "left before the silence, at {}", s.host.t);
        s.run(165_000);
        assert!(s.shown);
        s.run(20_000);
        assert!(!s.shown && !s.host.paused && s.host.t > 781.);
    }

    #[test]
    fn works_with_youtube_as_the_page() {
        let mut s = Sim::new(YouTube, 500.);
        s.run(500);
        s.ask(Twitch);
        s.run(5_000);
        assert!(s.shown);
        s.run(100_000);
        assert!(!s.shown && !s.host.paused, "back to YouTube for the muted part");
        s.run(190_000);
        assert!(s.shown, "and to Twitch again");
    }

    #[test]
    fn choosing_twitch_in_a_muted_part_is_respected() {
        let mut s = Sim::new(Twitch, 650.);
        s.run(6_000);
        assert!(s.shown);
        s.ask(Twitch);
        s.run(30_000);
        assert!(!s.shown && !s.host.paused);
    }

    #[test]
    fn off_and_ask_never_switch() {
        for mode in [AutoMode::Off, AutoMode::Ask] {
            let mut s = Sim::new(Twitch, 590.);
            s.mode = mode;
            s.run(30_000);
            assert!(!s.shown);
            assert!(s.s.muted_soon(Twitch, &s.b).is_some());
        }
    }

    #[test]
    fn a_dead_partner_fails_once_with_a_link() {
        let mut s = Sim::new(Twitch, 570.);
        s.load = None;
        s.run(60_000);
        assert!(!s.shown && !s.host.paused, "the page's own player was never interrupted");
        let (_, url) = s.s.problem.clone().unwrap();
        assert!(url.unwrap().contains("watch?v=y&t="));
        s.s.problem = None;
        s.run(60_000);
        assert!(s.s.problem.is_none(), "does not keep retrying");
    }

    #[test]
    fn nothing_to_switch_to() {
        let mut s = Sim::new(Twitch, 3_100.);
        s.run(200);
        s.ask(YouTube);
        s.run(300);
        assert!(s.s.problem.as_ref().unwrap().0.contains("no video of this moment"));
        assert!(!s.shown && !s.host.paused);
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
    fn adverts_freeze_the_clock() {
        let mut s = Sim::new(Twitch, 100.);
        s.run(1_000);
        let before = s.s.clock();
        s.host.ad = true;
        s.host.t = 3.;
        s.run(5_000);
        assert_eq!(s.s.clock(), before);
    }

    #[test]
    fn survives_the_embedded_player_vanishing() {
        let mut s = Sim::new(Twitch, 100.);
        s.run(500);
        s.ask(YouTube);
        s.run(6_000);
        assert!(s.shown);
        s.partner = None;
        s.run(7_000);
        assert!(!s.shown && s.s.active == Host && s.s.problem.is_some());
    }

    #[test]
    fn a_covered_player_cannot_be_woken_by_a_shortcut() {
        let mut s = Sim::new(Twitch, 100.);
        s.run(500);
        s.ask(YouTube);
        s.run(6_000);
        s.host.muted = true;
        s.host.paused = false;
        s.run(200);
        assert!(s.host.paused);
    }
}
