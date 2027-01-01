//! Keeps the right stretch of chat loaded around the moment being watched.
use crate::{
    model::*,
    time::{Clock, Now, Pos},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

const BEHIND: i64 = 30_000;
const AHEAD: i64 = 60_000;
/// Older chat than this is dropped.
const KEEP: i64 = 600_000;
/// Further past the loaded chat than this, start over instead of catching up.
const JUMP: i64 = 45_000;
const MAX_BATCH: i64 = 8;
/// Chat may correct the beginning of what is loaded by this much without loading it again.
const SLACK: i64 = 5_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub platform: Platform,
    pub vod: String,
    /// Where to look. On Twitch, the places follow each other. On YouTube, all after the first are only to
    /// find out how far chat can be believed.
    pub positions: Vec<Pos>,
    generation: u32,
}

/// Loading progress of one platform's chat. `from..to` is loaded without holes.
#[derive(Debug)]
pub struct Feed {
    pub platform: Platform,
    pub from: Clock,
    pub to: Clock,
    /// Which VOD is being loaded, and what there is of it. This stays true when it turns out later that
    /// these places are from other moments.
    part: Option<(String, Range<Pos>)>,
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
            part: None,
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

    /// Where in this video to go on.
    fn next(&self, vod: &Vod) -> Pos {
        match &self.part {
            Some((id, part)) if *id == vod.id => part.end,
            _ => vod.pos(self.to.max(vod.start())),
        }
    }

    /// What to fetch next, if anything. `now` paces retries; `no_chat` lists VODs known to have no chat.
    pub fn plan(&mut self, b: &Broadcast, store: &mut Store, clock: Clock, now: Now, no_chat: &[String]) -> Option<Request> {
        if let Some((id, part)) = &self.part
            && let Some(vod) = b.get(self.platform, id)
        {
            self.to = vod.clock(part.end);
            // If `from` is now well before the part, something is missing. Start over.
            self.started &= vod.pos(self.from).max(Pos(0)) > part.start - SLACK;
        }
        if !self.started || clock < self.from || clock > self.to + JUMP {
            self.started = true;
            self.generation += 1; // answers still on their way are for the old spot
            self.busy = false;
            self.from = clock - BEHIND;
            self.to = self.from;
            self.part = None;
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
            .min_by_key(|v| v.start());
        let Some(vod) = vod.filter(|v| v.start() < clock + AHEAD) else {
            self.to = clock + AHEAD;
            return None;
        };
        let pos = self.next(vod);
        let step = (self.span * 7 / 10).max(1_000);
        let count = match self.platform {
            Platform::Twitch => ((clock + AHEAD - vod.clock(pos)) / step + 1).clamp(1, MAX_BATCH),
            Platform::YouTube => 1,
        };
        let mut positions: Vec<_> = (0..count).map(|i| pos + i * step).filter(|p| vod.contains(*p)).collect();
        positions.extend(vod.time.questions(pos));
        self.busy = true;
        Some(Request { platform: self.platform, vod: vod.id.clone(), positions, generation: self.generation })
    }

    /// Files the answer. Also learns from it which moment is where in the video.
    pub fn apply(&mut self, req: &Request, mut pages: Vec<Page>, b: &mut Broadcast, store: &mut Store, now: Now) {
        if req.generation != self.generation {
            return;
        }
        let Some(vod) = b.get_mut(req.platform, &req.vod) else {
            self.busy = false;
            return;
        };
        // Asked too often, Twitch sends empty pages for some seconds. A VOD in which nobody ever wrote looks the same.
        let some = pages.first().is_some_and(|p| !p.msgs.is_empty());
        if !some && req.platform == Platform::Twitch && (vod.has_chat || self.failures < 3) {
            return self.fail(req, "no messages came".into(), now);
        }
        (self.busy, self.failures, self.error) = (false, 0, None);
        vod.has_chat |= some;
        vod.time.hear(&req.positions, pages.iter().flat_map(|p| &p.msgs).map(|m| (m.at, m.clock)));
        let first = req.positions[0];
        let want = self.next(vod);
        if req.platform == Platform::YouTube {
            pages.truncate(1);
            // What is wanted may now turn out to be somewhere else in the video, or it may be open where it
            // is. Then ask again.
            let here = want == first || pages.iter().any(|p| (p.lo..=p.hi).contains(&want));
            if !here || !vod.time.questions(want).is_empty() {
                return;
            }
        }
        let mut cover = first;
        let mut last = None;
        let mut finished = false;
        for (i, mut p) in pages.into_iter().enumerate() {
            if i > 0 {
                // Twitch rounds to whole seconds. So where pages only touch, messages may be missing between
                // them, unless both have the same one, or there is no second in between to ask for.
                let joined =
                    p.msgs.iter().any(|m| last.as_ref() == Some(&m.id)) || req.positions[i] - req.positions[i - 1] <= 1_000;
                if p.msgs.is_empty() || (p.lo >= cover && !joined) {
                    break; // perhaps a hole: ask again from `cover`
                }
            }
            if p.hi >= cover {
                last = p.msgs.last().map(|m| m.id.clone());
            }
            let ahead = p.hi - req.positions[i];
            if ahead > 0 {
                self.span = ahead;
            }
            cover = cover.max(p.hi);
            finished = !p.more;
            for m in &mut p.msgs {
                m.clock = vod.time.belongs(m.at, m.clock);
            }
            store.add(p.msgs);
            if finished {
                break;
            }
        }
        if cover <= first {
            // Nothing newer came back: either more messages than fit in one second, or silence.
            cover = first + if req.platform == Platform::Twitch { 1_000 } else { 10_000 };
        }
        // Not past the end, since another video may begin there.
        let end = Pos(vod.time.len);
        let end = if finished { end } else { cover.min(end) };
        let start = match self.part.take() {
            Some((id, part)) if id == vod.id => part.start,
            Some(_) => Pos(0), // goes on from the video before
            None => want,
        };
        self.to = vod.clock(end);
        self.part = Some((vod.id.clone(), start..end));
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

/// Sorted by time; the platform and id break ties.
type Key = (Clock, Platform, String);

#[derive(Debug, Default)]
pub struct Store {
    msgs: BTreeMap<Key, ChatMsg>,
    /// What is in there. A message that comes again may have been moved to another moment since.
    ids: BTreeSet<(Platform, String)>,
}

impl Store {
    pub fn add(&mut self, msgs: Vec<ChatMsg>) {
        for m in msgs {
            if self.ids.insert((m.platform, m.id.clone())) {
                self.msgs.insert((m.clock, m.platform, m.id.clone()), m);
            }
        }
    }
    fn clear(&mut self, p: Platform) {
        self.trim(p, Clock(i64::MAX));
    }
    fn trim(&mut self, p: Platform, before: Clock) {
        self.msgs.retain(|k, _| k.1 != p || k.0 >= before);
        self.ids = self.msgs.values().map(|m| (m.platform, m.id.clone())).collect();
    }
    /// Messages with `after < clock <= until`, oldest first.
    pub fn between(&self, after: Clock, until: Clock) -> impl DoubleEndedIterator<Item = &ChatMsg> {
        let key = |c: Clock| (c, Platform::Twitch, String::new());
        self.msgs.range(key(after + 1)..key((until + 1).max(after + 1))).map(|(_, m)| m)
    }
}

/// The first and the last moment that can be drawn without one platform missing. A feed that is failing
/// does not hold up the other.
pub fn drawable(feeds: &[Feed], clock: Clock) -> (Clock, Clock) {
    let ok = || feeds.iter().filter(|f| f.error.is_none() && f.started);
    let from = ok().map(|f| f.from).max().unwrap_or(clock);
    let to = ok().map(|f| f.to - 1).min().unwrap_or(clock);
    (from, to.min(clock))
}

#[cfg(test)]
mod tests;
