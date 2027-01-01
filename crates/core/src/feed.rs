//! Keeps the right stretch of chat loaded around the moment being watched.
use crate::model::*;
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
    /// Positions to ask for, in order. More than one only for Twitch.
    pub positions: Vec<i64>,
    generation: u32,
}

/// Loading progress of one platform's chat. `from..to` is loaded without holes.
#[derive(Debug)]
pub struct Feed {
    pub platform: Platform,
    pub from: i64,
    pub to: i64,
    started: bool,
    generation: u32,
    busy: bool,
    /// How much time one page covers, learned as we go.
    span: i64,
    failures: u32,
    retry_at: i64,
    pub error: Option<String>,
}

impl Feed {
    pub fn new(platform: Platform) -> Self {
        Self {
            platform,
            from: 0,
            to: 0,
            started: false,
            generation: 0,
            busy: false,
            span: 10_000,
            failures: 0,
            retry_at: 0,
            error: None,
        }
    }

    /// Forget what is loaded, for when the list of VODs changed.
    pub fn restart(&mut self) {
        self.started = false;
    }

    /// What to fetch next, if anything. `now` is the real current time, used to pace retries;
    /// `no_chat` lists VODs known to have no chat.
    pub fn plan(&mut self, b: &Broadcast, store: &mut Store, clock: i64, now: i64, no_chat: &[String]) -> Option<Request> {
        if !self.started || clock < self.from || clock > self.to + JUMP {
            self.started = true;
            self.generation += 1; // answers still on their way are for the old spot
            self.busy = false;
            self.from = clock - BEHIND;
            self.to = self.from;
            self.retry_at = 0;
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
        let pos = self.to - vod.start;
        let step = (self.span * 7 / 10).max(1_000);
        let count = match self.platform {
            Platform::Twitch => ((clock + AHEAD - self.to) / step + 1).clamp(1, MAX_BATCH),
            Platform::YouTube => 1,
        };
        self.busy = true;
        Some(Request {
            platform: self.platform,
            vod: vod.id.clone(),
            positions: (0..count).map(|i| pos + i * step).filter(|p| *p < vod.len).collect(),
            generation: self.generation,
        })
    }

    /// Files the answer. Also corrects the VOD's start from the chat's timestamps.
    pub fn apply(&mut self, req: &Request, pages: Vec<Page>, b: &mut Broadcast, store: &mut Store) {
        if req.generation != self.generation {
            return;
        }
        (self.busy, self.failures, self.error) = (false, 0, None);
        let Some(vod) = b.get_mut(req.platform, &req.vod) else { return };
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
            if i > 0 && (p.msgs.is_empty() || p.lo > cover) {
                break; // a hole: ask again from `cover`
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
        let reached = if finished { vod.end() } else { vod.start + cover };
        self.to = self.to.max(reached);
    }

    pub fn fail(&mut self, req: &Request, error: String, now: i64) {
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
type Key = (i64, Platform, String);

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
    fn trim(&mut self, p: Platform, before: i64) {
        self.msgs.retain(|k, _| k.1 != p || k.0 >= before);
    }
    /// Messages with `after < clock <= until`, oldest first.
    pub fn between(&self, after: i64, until: i64) -> impl DoubleEndedIterator<Item = &ChatMsg> {
        let key = |c: i64| (c, Platform::Twitch, String::new());
        self.msgs.range(key(after + 1)..key((until + 1).max(after + 1))).map(|(_, m)| m)
    }
}

/// The stretch that can be drawn without one platform missing from it. A feed that is failing
/// does not hold up the other.
pub fn drawable(feeds: &[Feed], clock: i64) -> (i64, i64) {
    let ok = || feeds.iter().filter(|f| f.error.is_none() && f.started);
    let from = ok().map(|f| f.from).max().unwrap_or(clock);
    let to = ok().map(|f| f.to).min().unwrap_or(clock);
    (from, to.min(clock))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    /// A pretend server: one message every `gap` ms, `size` per page, a few before the asked position.
    fn serve(vod: &Vod, pos: i64, gap: i64, size: i64, whole_seconds: bool) -> Page {
        let first = ((pos / gap) - size / 4).max(0);
        let all: Vec<i64> = (first..first + size).map(|i| i * gap).filter(|p| *p < vod.len).collect();
        let r = |p: i64| if whole_seconds { p / 1000 * 1000 } else { p };
        Page {
            lo: all.first().map_or(0, |p| r(*p)),
            hi: all.last().map_or(0, |p| r(*p)),
            more: (first + size) * gap < vod.len,
            start: Some(vod.start),
            msgs: all
                .iter()
                .map(|p| ChatMsg {
                    clock: vod.start + p,
                    platform: vod.platform,
                    id: p.to_string(),
                    author: String::new(),
                    color: None,
                    badges: vec![],
                    body: vec![],
                    kind: Kind::Normal,
                })
                .collect(),
        }
    }

    fn fill(f: &mut Feed, b: &mut Broadcast, s: &mut Store, clock: i64, gap: i64) -> usize {
        let mut n = 0;
        while let Some(r) = f.plan(b, s, clock, 0, &[]) {
            let v = b.get(r.platform, &r.vod).unwrap().clone();
            let pages = r.positions.iter().map(|p| serve(&v, *p, gap, 58, v.platform == Twitch)).collect();
            f.apply(&r, pages, b, s);
            n += 1;
            assert!(n < 200, "never finishes");
        }
        n
    }

    fn expect(s: &Store, from: i64, to: i64, gap: i64) {
        let got: Vec<i64> = s.between(from, to).map(|m| m.clock).collect();
        let want: Vec<i64> = (from / gap + 1..=to / gap).map(|i| i * gap).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn no_holes_at_any_chat_speed() {
        for gap in [90_000, 2_000, 170, 40] {
            let mut b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
            let (mut f, mut s) = (Feed::new(Twitch), Store::default());
            let requests = fill(&mut f, &mut b, &mut s, 600_000, gap);
            expect(&s, 571_000, 660_000, gap);
            assert!(requests <= 30, "gap {gap}: {requests} requests");
            fill(&mut f, &mut b, &mut s, 640_000, gap);
            expect(&s, 571_000, 700_000, gap);
        }
    }

    #[test]
    fn too_fast_chat_still_moves_forward() {
        let mut b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
        let (mut f, mut s) = (Feed::new(Twitch), Store::default());
        fill(&mut f, &mut b, &mut s, 600_000, 10);
        assert!(f.to >= 660_000);
    }

    #[test]
    fn crosses_from_one_part_to_the_next() {
        let mut b = Broadcast { vods: vec![vod(Twitch, "1", 0, 600), vod(Twitch, "2", 620, 600)], nudge: 0 };
        let (mut f, mut s) = (Feed::new(Twitch), Store::default());
        fill(&mut f, &mut b, &mut s, 590_000, 1_000);
        assert!(s.between(570_000, 599_500).count() >= 29);
        assert_eq!(s.between(599_500, 619_500).count(), 0);
        assert!(s.between(619_500, 650_000).count() >= 30);
    }

    #[test]
    fn jumping_discards_late_answers() {
        let mut b = Broadcast { vods: vec![vod(YouTube, "y", 0, 9000)], nudge: 0 };
        let (mut f, mut s) = (Feed::new(YouTube), Store::default());
        let old = f.plan(&b, &mut s, 100_000, 0, &[]).unwrap();
        let new = f.plan(&b, &mut s, 5_000_000, 0, &[]).unwrap();
        let v = b.vods[0].clone();
        f.apply(&old, vec![serve(&v, 70_000, 1000, 58, false)], &mut b, &mut s);
        assert_eq!(s.between(0, 9_000_000).count(), 0);
        f.apply(&new, vec![serve(&v, new.positions[0], 1000, 58, false)], &mut b, &mut s);
        assert!(s.between(0, 9_000_000).count() > 0);
    }

    #[test]
    fn failures_back_off_and_do_not_block_the_other_chat() {
        let b = Broadcast { vods: vec![vod(Twitch, "1", 0, 7200)], nudge: 0 };
        let (mut f, mut s) = (Feed::new(Twitch), Store::default());
        let r = f.plan(&b, &mut s, 600_000, 0, &[]).unwrap();
        f.fail(&r, "x".into(), 0);
        assert!(f.error.is_none() && f.plan(&b, &mut s, 600_000, 1_000, &[]).is_none());
        let r = f.plan(&b, &mut s, 600_000, 2_000, &[]).unwrap();
        f.fail(&r, "x".into(), 2_000);
        assert!(f.error.is_some());
        let mut y = Feed::new(YouTube);
        y.plan(&b, &mut s, 600_000, 0, &[]);
        assert_eq!(drawable(&[f, y], 600_000), (570_000, 600_000));
    }
}
