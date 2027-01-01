//! Decides when and how to move the picture between the page's own player (the host) and the
//! other site's player embedded over it (the partner). Pure logic: states in, commands out.
use crate::{
    model::*,
    time::{Clock, Now, Pos},
};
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
/// Close enough when nothing better can be had.
const NEAR: i64 = 5_000;
const MAX_SEEKS: u8 = 3;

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
    pub fn pos(&self) -> Pos {
        Pos::from_secs(self.t)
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

fn seek(side: Side, pos: Pos) -> Cmd {
    Cmd::Seek { side, t: pos.secs() }
}

/// A switch under way.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Move {
    to: Side,
    since: Now,
    /// When the player being moved to was last told to play.
    kicked: Option<Now>,
    seeks: u8,
    /// After a seek, do not judge the player before this.
    wait: Now,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    /// Partner is loading, silently and out of sight.
    Preloading {
        target: Pos,
        since: Now,
        kicked: Now,
    },
    Preloaded,
    Moving(Move),
}

/// Watches over an embedded player that was just switched to, in case it pauses itself.
#[derive(Clone, Copy, Debug)]
struct Hold {
    until: Now,
    /// Not before this, to give the last attempt time.
    next: Now,
}

/// How the user had the shown player.
#[derive(Clone, Copy, Debug)]
struct Wish {
    paused: bool,
    vol: f64,
    muted: bool,
}

/// What one tick goes by.
struct Scene<'a> {
    now: Now,
    /// The moment being watched.
    clock: Clock,
    host: &'a PlayerState,
    partner: Option<&'a PlayerState>,
    b: &'a Broadcast,
    mode: AutoMode,
}

impl<'a> Scene<'a> {
    fn player(&self, side: Side) -> Option<&'a PlayerState> {
        match side {
            Host => Some(self.host),
            Partner => self.partner,
        }
    }
}

#[derive(Debug)]
pub struct Switcher {
    pub active: Side,
    phase: Phase,
    mounted: Option<String>,
    /// We are on the other site only because Twitch was muted.
    automatic: bool,
    /// A muted part the user chose to stay in, or where switching failed.
    declined: Option<Range<Clock>>,
    /// The muted part the waiting player is already cued up for.
    cued: Option<Clock>,
    /// The embedded player should be there, but has not been since then.
    lost_since: Option<Now>,
    hold: Option<Hold>,
    wish: Option<Wish>,
    clock: Option<Clock>,
    /// After an advert on the newly shown player, go back to this moment.
    after_ad: Option<Clock>,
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
            wish: None,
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
        matches!(self.phase, Phase::Moving(_) | Phase::Preloading { .. })
    }
    pub fn moving_to(&self, host: Platform) -> Option<Platform> {
        match self.phase {
            Phase::Moving(m) => Some(if m.to == Host { host } else { host.other() }),
            _ => None,
        }
    }
    /// The moment being watched. Stands still during adverts.
    pub fn clock(&self) -> Option<Clock> {
        self.clock
    }

    /// The user asked for this site.
    #[must_use = "the players have to be told"]
    pub fn request(&mut self, site: Platform, host: Platform, b: &Broadcast, now: Now) -> Vec<Cmd> {
        let to = if site == host { Host } else { Partner };
        self.automatic = false;
        self.problem = None;
        if site == Platform::Twitch {
            self.declined = self.muted_at(b, 0, 0);
        }
        if to != self.active {
            self.start(to, now);
            return vec![];
        }
        if self.moving_to(host).is_none() {
            return vec![];
        }
        self.phase = self.rest();
        vec![Cmd::Pause { side: to.other() }]
    }

    /// The user looks about to ask for the other site.
    #[must_use = "the players have to be told"]
    pub fn hint(&mut self, host: Platform, b: &Broadcast, now: Now) -> Vec<Cmd> {
        match self.clock {
            Some(c) if self.active == Host && self.phase == Phase::Idle => self.preload(host, b, c, now),
            _ => vec![],
        }
    }

    fn start(&mut self, to: Side, now: Now) {
        self.phase = Phase::Moving(Move { to, since: now, kicked: None, seeks: 0, wait: Now(0) });
    }

    /// The phase to be in when nothing is going on.
    fn rest(&self) -> Phase {
        if self.mounted.is_some() { Phase::Preloaded } else { Phase::Idle }
    }

    fn preload(&mut self, host: Platform, b: &Broadcast, clock: Clock, now: Now) -> Vec<Cmd> {
        let Some((v, pos)) = b.locate(host.other(), clock) else { return vec![] };
        self.phase = Phase::Preloading { target: pos, since: now, kicked: Now(0) };
        self.mounted = Some(v.id.clone());
        vec![Cmd::Mount { site: v.platform, id: v.id.clone(), t: pos.secs() }]
    }

    /// The muted Twitch part covering the moment being watched, starting within `ahead` ms, or that
    /// ended less than `behind` ms ago.
    fn muted_at(&self, b: &Broadcast, ahead: i64, behind: i64) -> Option<Range<Clock>> {
        let (v, pos) = b.locate(Platform::Twitch, self.clock?)?;
        let r = v.muted.iter().find(|r| r.start <= pos + ahead && pos - behind < r.end)?;
        Some(v.clock(r.start)..v.clock(r.end))
    }

    /// For the "ask" setting: how long the silence ahead (or around us) lasts.
    pub fn muted_soon(&self, host: Platform, b: &Broadcast) -> Option<i64> {
        let on = if self.active == Host { host } else { host.other() };
        let clock = self.clock.filter(|c| on == Platform::Twitch && b.locate(Platform::YouTube, *c).is_some())?;
        let part = self.muted_at(b, PRELOAD, 0).filter(|r| self.declined.as_ref() != Some(r))?;
        Some(part.end - part.start.max(clock))
    }

    /// Just after a switch, an embedded player may have paused itself.
    fn paused_by_user(&self, p: &PlayerState) -> bool {
        p.paused && self.hold.is_none()
    }

    #[must_use = "the players have to be told"]
    pub fn tick(
        &mut self,
        now: Now,
        host: &PlayerState,
        partner: Option<&PlayerState>,
        b: &Broadcast,
        mode: AutoMode,
    ) -> Vec<Cmd> {
        // Ignore a partner frame that is not the video we asked for.
        let partner = partner.filter(|p| self.mounted.as_ref() == Some(&p.id));
        let waiting = self.active == Host && self.in_motion();
        if partner.is_some() || self.mounted.is_none() || waiting {
            self.lost_since = None;
        } else if now - *self.lost_since.get_or_insert(now) >= LOST {
            return self.lost(host, b);
        }
        let Some(cur) = (if self.active == Host { Some(host) } else { partner }) else { return vec![] };

        let moving = matches!(self.phase, Phase::Moving(_));
        self.hold = self.hold.filter(|h| moving || now <= h.until).map(|h| {
            // Only time spent playing counts.
            if moving || cur.ad || !cur.ready { Hold { until: now + HOLD, ..h } } else { h }
        });
        if cur.ad && cur.paused && !moving {
            self.hold = None; // adverts do not pause themselves
        }
        self.wish = Some(Wish { paused: self.paused_by_user(cur), vol: cur.vol, muted: cur.muted });
        if !cur.ad {
            if let Some(back_to) = self.after_ad.take() {
                let here = b.clock(cur.site, &cur.id, cur.pos());
                if let Some((_, pos)) = b.locate(cur.site, back_to).filter(|_| here.is_some_and(|h| (h - back_to).abs() > 2_000))
                {
                    return vec![seek(self.active, pos)];
                }
            }
            self.clock = b.clock(cur.site, &cur.id, cur.pos()).or(self.clock);
        }
        let Some(clock) = self.clock else {
            // The page opened with an advert. Until it ends there is no moment to move to.
            if let Phase::Moving(m) = &mut self.phase {
                m.since = now;
            }
            return vec![];
        };

        let sc = Scene { now, clock, host, partner, b, mode };
        match self.phase {
            Phase::Idle | Phase::Preloaded => self.settled(&sc, cur),
            Phase::Preloading { target, since, kicked } => self.preloading(&sc, cur, target, since, kicked),
            Phase::Moving(m) => self.moving(&sc, m, cur),
        }
    }

    /// The page threw the embedded player away, or it crashed.
    fn lost(&mut self, host: &PlayerState, b: &Broadcast) -> Vec<Cmd> {
        if self.active == Host {
            // Nobody was watching it. Load it afresh when it is needed.
            (self.mounted, self.cued, self.lost_since, self.phase) = (None, None, None, Phase::Idle);
            return vec![];
        }
        let back = self.clock.and_then(|c| b.locate(host.site, c)).filter(|(v, _)| v.id == host.id).map(|(_, pos)| pos);
        *self = Self {
            clock: self.clock,
            declined: self.declined.take(),
            wish: self.wish,
            problem: Some(("The embedded player stopped responding.".into(), None)),
            ..Self::default()
        };
        let mut c = vec![Cmd::Show { on: false }];
        c.extend(back.map(|pos| seek(Host, pos)));
        if let Some(w) = self.wish {
            c.push(Cmd::Audio { side: Host, vol: w.vol, muted: w.muted });
            c.push(if w.paused { Cmd::Pause { side: Host } } else { Cmd::Play { side: Host } });
        }
        c
    }

    /// Twitch is silent, or about to be, and the user wants to be moved.
    fn must_leave(&self, sc: &Scene, cur: &PlayerState) -> bool {
        sc.mode == AutoMode::Auto
            && cur.site == Platform::Twitch
            && !cur.paused
            && self.muted_at(sc.b, EARLY, 0).is_some_and(|r| self.declined.as_ref() != Some(&r))
            && sc.b.locate(Platform::YouTube, sc.clock).is_some()
    }

    fn settled(&mut self, sc: &Scene, cur: &PlayerState) -> Vec<Cmd> {
        let other = self.active.other();
        let idle = sc.player(other);
        // Keyboard shortcuts can wake the covered player.
        if idle.is_some_and(|p| !p.paused && !p.ad) {
            return vec![Cmd::Pause { side: other }];
        }
        if let Some(h) = self.hold.as_mut().filter(|h| cur.paused && sc.now >= h.next) {
            h.next = sc.now + INSIST / 2;
            return vec![Cmd::Play { side: self.active }];
        }
        if cur.site == Platform::YouTube {
            // Once sound is back, return, unless Twitch's video of this moment is on another page.
            let there = || {
                let v = sc.b.locate(Platform::Twitch, sc.clock);
                v.is_some_and(|(v, _)| other == Partner || v.id == sc.host.id)
            };
            if self.automatic && self.muted_at(sc.b, PRELOAD, LATE).is_none() && there() {
                self.start(other, sc.now);
            }
            return vec![];
        }
        if self.must_leave(sc, cur) {
            self.automatic = true;
            self.start(other, sc.now);
            return vec![];
        }
        let Some(part) = self.muted_at(sc.b, PRELOAD, 0) else {
            self.declined = None;
            return vec![];
        };
        if sc.mode == AutoMode::Off || self.declined.as_ref() == Some(&part) || self.cued == Some(part.start) {
            return vec![];
        }
        let at = part.start.max(sc.clock);
        let cmds = if self.phase == Phase::Idle {
            self.preload(sc.host.site, sc.b, at, sc.now)
        } else {
            let cue = sc.b.locate(Platform::YouTube, at).filter(|(v, _)| idle.is_some_and(|p| p.id == v.id));
            cue.map(|(_, pos)| seek(other, pos)).into_iter().collect()
        };
        // With nothing to do, the other video may just not have been found yet. Look again next time.
        if !cmds.is_empty() {
            self.cued = Some(part.start);
        }
        cmds
    }

    fn preloading(&mut self, sc: &Scene, cur: &PlayerState, target: Pos, since: Now, kicked: Now) -> Vec<Cmd> {
        if self.must_leave(sc, cur) {
            // No more time to prepare: a real switch takes over from here.
            self.automatic = true;
            self.start(Partner, sc.now);
            return vec![];
        }
        if let Some(p) = sc.partner {
            if p.running() || p.ad {
                self.phase = Phase::Preloaded;
                return vec![Cmd::Pause { side: Partner }, seek(Partner, target)];
            }
            if sc.now - kicked > INSIST {
                self.phase = Phase::Preloading { target, since, kicked: sc.now };
                return vec![Cmd::Audio { side: Partner, vol: p.vol, muted: true }, Cmd::Play { side: Partner }];
            }
        }
        if sc.now - since > TIMEOUT {
            self.phase = Phase::Preloaded; // leave it; a real switch will report the problem
        }
        vec![]
    }

    fn moving(&mut self, sc: &Scene, m: Move, from: &PlayerState) -> Vec<Cmd> {
        let to = m.to;
        let site = if to == Host { sc.host.site } else { sc.host.site.other() };
        let Some((v, pos)) = sc.b.locate(site, sc.clock) else {
            return self.give_up(to, sc.b, format!("{} has no video of this moment.", site.name()), None);
        };
        if to == Host && v.id != sc.host.id {
            // The stream was split and we have moved into a different part.
            self.phase = Phase::Preloaded;
            return vec![Cmd::Open { url: v.url(pos) }];
        }
        if to == Partner && self.mounted.as_ref() != Some(&v.id) {
            self.mounted = Some(v.id.clone());
            return vec![Cmd::Mount { site, id: v.id.clone(), t: pos.secs() }];
        }
        if sc.now - m.since > TIMEOUT {
            if to == Partner {
                self.mounted = None; // another try should start with a fresh player
            }
            return self.give_up(to, sc.b, format!("The {} video did not start here.", site.name()), Some(v.url(pos)));
        }
        let Some(p) = sc.player(to) else { return vec![] };
        let Some(kicked) = m.kicked else {
            self.phase = Phase::Moving(Move { kicked: Some(sc.now), wait: sc.now + SETTLE, ..m });
            return vec![Cmd::Audio { side: to, vol: from.vol, muted: true }, seek(to, pos), Cmd::Play { side: to }];
        };
        if p.ad {
            // Show the advert rather than hiding it, then return to this moment.
            self.after_ad = Some(sc.clock);
            return self.commit(sc.now, to, from);
        }
        if sc.now < m.wait {
            return vec![];
        }
        if p.running() {
            let off = (p.pos() - pos).abs();
            // A paused video stands still while this one runs, so they cannot be lined up as closely.
            let enough = if from.paused { NEAR } else { CLOSE };
            if off > enough && m.seeks < MAX_SEEKS {
                self.phase = Phase::Moving(Move { seeks: m.seeks + 1, wait: sc.now + SETTLE, ..m });
                // Aim a little ahead, since seeking takes time too.
                return vec![seek(to, pos + 100 + 50 * i64::from(m.seeks))];
            }
            if off <= NEAR {
                return self.commit(sc.now, to, from);
            }
        }
        if sc.now - kicked > INSIST {
            self.phase = Phase::Moving(Move { kicked: Some(sc.now), ..m });
            return vec![Cmd::Play { side: to }];
        }
        vec![]
    }

    fn commit(&mut self, now: Now, to: Side, from: &PlayerState) -> Vec<Cmd> {
        let paused = self.paused_by_user(from);
        self.active = to;
        self.hold = (to == Partner && !paused).then_some(Hold { until: now + HOLD, next: now + INSIST / 2 });
        self.phase = self.rest();
        let mut c = vec![
            Cmd::Pause { side: to.other() },
            Cmd::Show { on: to == Partner },
            Cmd::Audio { side: to, vol: from.vol, muted: from.muted },
        ];
        if paused {
            c.push(Cmd::Pause { side: to });
        }
        c
    }

    fn give_up(&mut self, to: Side, b: &Broadcast, text: String, url: Option<String>) -> Vec<Cmd> {
        // Do not keep trying for the same muted part.
        self.declined = self.muted_at(b, PRELOAD, 0);
        self.phase = self.rest();
        self.automatic = false;
        self.problem = Some((text, url));
        vec![Cmd::Pause { side: to }]
    }
}

#[cfg(test)]
mod tests;
