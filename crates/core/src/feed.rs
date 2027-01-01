//! Keeps the right stretch of chat loaded around the moment being watched.
use crate::{
    model::*,
    time::{Clock, Now, Pos},
};
use std::collections::BTreeMap;

const BEHIND: i64 = 30_000;
const AHEAD: i64 = 60_000;
/// Older chat than this is dropped.
const KEEP: i64 = 600_000;
/// Further past the loaded chat than this, start over instead of catching up.
const JUMP: i64 = 45_000;
const MAX_BATCH: i64 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub platform: Platform,
    pub vod: String,
    /// What to ask for, in order. More than one only for Twitch.
    pub positions: Vec<Pos>,
    generation: u32,
}

/// Loading progress of one platform's chat. `from..to` is loaded without holes.
#[derive(Debug)]
pub struct Feed {
    pub platform: Platform,
    pub from: Clock,
    pub to: Clock,
    started: bool,
    generation: u32,
    busy: bool,
    /// How much time one page covers, learned as we go.
    span: i64,
    failures: u32,
    /// Nothing is asked for before this.
    pub retry_at: Now,
    pub error: Option<String>,
}

impl Feed {
    pub fn new(platform: Platform) -> Self {
        Self {
            platform,
            from: Clock(0),
            to: Clock(0),
            started: false,
            generation: 0,
            busy: false,
            span: 10_000,
            failures: 0,
            retry_at: Now(0),
            error: None,
        }
    }

    /// Forget what is loaded, for when the list of VODs changed.
    pub fn restart(&mut self) {
        self.started = false;
    }

    /// What to fetch next, if anything. `now` paces retries; `no_chat` lists VODs known to have no chat.
    pub fn plan(&mut self, b: &Broadcast, store: &mut Store, clock: Clock, now: Now, no_chat: &[String]) -> Option<Request> {
        if !self.started || clock < self.from || clock > self.to + JUMP {
            self.started = true;
            self.generation += 1; // answers still on their way are for the old spot
            self.busy = false;
            self.from = clock - BEHIND;
            self.to = self.from;
            self.retry_at = Now(0);
            store.clear(self.platform);
        }
        if self.busy || now < self.retry_at || self.to >= clock + AHEAD {
            return None;
        }
        if clock - self.from > KEEP * 2 {
            self.from = clock - KEEP;
            store.trim(self.platform, self.from);
        }
        // Skip over stretches without a VOD (or without chat).
        let vod = b
            .vods
            .iter()
            .filter(|v| v.platform == self.platform && v.end() > self.to && !no_chat.contains(&v.id))
            .min_by_key(|v| v.start);
        let Some(vod) = vod.filter(|v| v.start < clock + AHEAD) else {
            self.to = clock + AHEAD;
            return None;
        };
        self.to = self.to.max(vod.start);
        let pos = vod.pos(self.to);
        let step = (self.span * 7 / 10).max(1_000);
        let count = match self.platform {
            Platform::Twitch => ((clock + AHEAD - self.to) / step + 1).clamp(1, MAX_BATCH),
            Platform::YouTube => 1,
        };
        self.busy = true;
        Some(Request {
            platform: self.platform,
            vod: vod.id.clone(),
            positions: (0..count).map(|i| pos + i * step).filter(|p| vod.contains(*p)).collect(),
            generation: self.generation,
        })
    }

    /// Files the answer. Also corrects the VOD's start from the chat's timestamps.
    pub fn apply(&mut self, req: &Request, pages: Vec<Page>, b: &mut Broadcast, store: &mut Store, now: Now) {
        if req.generation != self.generation {
            return;
        }
        let Some(vod) = b.get_mut(req.platform, &req.vod) else {
            self.busy = false;
            return;
        };
        // Asked too often, Twitch sends empty pages for some seconds. A VOD in which nobody ever wrote looks the same.
        let empty = req.platform == Platform::Twitch && pages.first().is_none_or(|p| p.msgs.is_empty());
        if empty && (vod.source == StartSource::Chat || self.failures < 3) {
            return self.fail(req, "no messages came".into(), now);
        }
        (self.busy, self.failures, self.error) = (false, 0, None);
        let first = req.positions[0];
        let mut cover = first;
        let mut finished = false;
        for (i, p) in pages.into_iter().enumerate() {
            if let Some(start) = p.start {
                // Ignore wild values: an edited video can carry nonsense.
                if vod.source == StartSource::Metadata || (start - vod.start).abs() < 5_000 {
                    vod.start = start;
                    vod.source = StartSource::Chat;
                }
            }
            // Twitch rounds to whole seconds, so pages that only touch may have messages between them.
            if i > 0 && (p.msgs.is_empty() || p.lo >= cover) {
                break; // perhaps a hole: ask again from `cover`
            }
            let ahead = p.hi - req.positions[i];
            if ahead > 0 {
                self.span = ahead;
            }
            cover = cover.max(p.hi);
            finished = !p.more;
            store.add(p.msgs);
            if finished {
                break;
            }
        }
        if cover <= first {
            // Nothing newer came back: either more messages than fit in one second, or silence.
            cover = first + if req.platform == Platform::Twitch { 1_000 } else { 10_000 };
        }
        let reached = if finished { vod.end() } else { vod.clock(cover) };
        self.to = self.to.max(reached);
    }

    pub fn fail(&mut self, req: &Request, error: String, now: Now) {
        if req.generation != self.generation {
            return;
        }
        self.busy = false;
        self.failures += 1;
        self.retry_at = now + (1_000i64 << self.failures.min(5));
        // One hiccup is not worth reporting.
        if self.failures > 1 {
            self.error = Some(error);
        }
    }
}

/// Sorted by time; the platform and id break ties and weed out repeats.
type Key = (Clock, Platform, String);

#[derive(Debug, Default)]
pub struct Store {
    msgs: BTreeMap<Key, ChatMsg>,
}

impl Store {
    pub fn add(&mut self, msgs: Vec<ChatMsg>) {
        self.msgs.extend(msgs.into_iter().map(|m| ((m.clock, m.platform, m.id.clone()), m)));
    }
    fn clear(&mut self, p: Platform) {
        self.msgs.retain(|k, _| k.1 != p);
    }
    fn trim(&mut self, p: Platform, before: Clock) {
        self.msgs.retain(|k, _| k.1 != p || k.0 >= before);
    }
    /// Messages with `after < clock <= until`, oldest first.
    pub fn between(&self, after: Clock, until: Clock) -> impl DoubleEndedIterator<Item = &ChatMsg> {
        let key = |c: Clock| (c, Platform::Twitch, String::new());
        self.msgs.range(key(after + 1)..key((until + 1).max(after + 1))).map(|(_, m)| m)
    }
}

/// The stretch that can be drawn without one platform missing from it. A feed that is failing
/// does not hold up the other.
pub fn drawable(feeds: &[Feed], clock: Clock) -> (Clock, Clock) {
    let ok = || feeds.iter().filter(|f| f.error.is_none() && f.started);
    let from = ok().map(|f| f.from).max().unwrap_or(clock);
    let to = ok().map(|f| f.to).min().unwrap_or(clock);
    (from, to.min(clock))
}

#[cfg(test)]
mod tests;
