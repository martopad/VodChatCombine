//! Which moment of the stream is where in one of its videos.
//!
//! The times a site gives for a video are good to a few seconds. But when the connection fails, the video can
//! lose a piece of the stream, and everything after that sits earlier in it than those times say.
//!
//! YouTube's chat knows better. Each message has a time and a place in the video, exact to a tenth of a
//! second. Only while the connection is failing, the stream reaches YouTube up to two minutes late, and chat
//! is wrong by as much. But then it is wrong by a different amount every few seconds. So chat is believed
//! where it says the same for five minutes. Elsewhere, the last such stretch before counts.
//!
//! What the video has lost does not come back. So where the start seems to get earlier again, the stream was
//! just late before that, by the same amount for a while.
use crate::time::{Clock, Pos};
use std::collections::{BTreeMap, BTreeSet};

/// How long chat has to say the same to be believed.
const LONG: i64 = 300_000;
/// How long it can say the same by chance.
const SHORT: i64 = 60_000;
/// What counts as the same.
const STILL: i64 = 500;
/// The times of the site are good to this much.
const CLOSE: i64 = 5_000;
/// One message in this time is enough.
const EVERY: i64 = 1_000;

/// A message. Going by it, position 0 was broadcast at `start`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    at: Pos,
    start: Clock,
}

/// A stretch over which chat says the same.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stretch {
    /// It counts from here on. Its first message can be later, if nothing was heard in between.
    since: Pos,
    first: Pos,
    last: Pos,
    /// When position 0 was broadcast.
    start: Clock,
}

impl Stretch {
    fn clock(&self) -> Clock {
        self.start + self.since.0
    }
}

fn same(a: Clock, b: Clock) -> bool {
    (a - b).abs() <= STILL
}
fn close(a: Clock, b: Clock) -> bool {
    (a - b).abs() < CLOSE
}

#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    /// When position 0 was broadcast, by the times of the site.
    given: Clock,
    /// How long the video is.
    pub len: i64,
    /// Chat puts the start this much too early. None if chat has nothing to add.
    bias: Option<i64>,
    /// One message for every second at most.
    heard: BTreeMap<i64, Mark>,
    /// Places that were looked at.
    asked: BTreeSet<Pos>,
    /// What to go by before the first stretch.
    start: Clock,
    /// Where chat is believed. In order, both by place and by moment.
    sound: Vec<Stretch>,
}

impl Timeline {
    pub fn new(given: Clock, len: i64, bias: Option<i64>) -> Self {
        let (heard, asked) = (BTreeMap::new(), BTreeSet::new());
        Self { given, len, bias, heard, asked, start: given, sound: vec![] }
    }

    /// When this place in the video was broadcast.
    pub fn clock(&self, pos: Pos) -> Clock {
        let next = self.sound.partition_point(|s| s.since <= pos);
        let clock = self.start_before(next) + pos.0;
        self.sound.get(next).map_or(clock, |s| clock.min(s.clock()))
    }

    /// Where in the video this moment is. For one that the video has lost, where it goes on.
    pub fn pos(&self, clock: Clock) -> Pos {
        let next = self.sound.partition_point(|s| s.clock() <= clock);
        let pos = Pos(clock - self.start_before(next));
        self.sound.get(next).map_or(pos, |s| pos.min(s.since))
    }

    fn start_before(&self, next: usize) -> Clock {
        self.sound[..next].last().map_or(self.start, |s| s.start)
    }

    /// The moment a message belongs to. That is when it was written, unless it sits somewhere else in the
    /// video: when the stream was late, or in a highlight on Twitch.
    pub fn belongs(&self, at: Pos, written: Clock) -> Clock {
        let there = self.clock(at) - self.bias.unwrap_or(0);
        // Messages from before the stream all sit at position 0.
        if at == Pos(0) || (-1_000..2_000).contains(&(written - there)) { written } else { there }
    }

    /// Learns from messages: where they are in the video, and when they were written. `asked` are the
    /// places that were looked at.
    pub fn hear(&mut self, asked: &[Pos], said: impl Iterator<Item = (Pos, Clock)>) {
        let Some(bias) = self.bias else { return };
        self.asked.extend(asked);
        for (at, written) in said.filter(|(at, _)| (1..self.len).contains(&at.0)) {
            self.heard.entry(at.0 / EVERY).or_insert(Mark { at, start: written - at.0 + bias });
        }
        let heard: Vec<_> = self.heard.values().copied().collect();
        self.sound.clear();
        let mut i = 0;
        while let Some(first) = heard.get(i) {
            let says = |m: &Mark| same(m.start, first.start);
            // A single stray message does not matter.
            let more = (i + 1..heard.len()).take_while(|j| says(&heard[*j]) || heard.get(j + 1).is_some_and(says));
            let end = i + 1 + more.count();
            let (mut here, before) = (&heard[i..end], i.checked_sub(1).map(|b| heard[b].at));
            i = end;
            // On its way up, the delay passes what it will settle on later. So if something else was said
            // before, it takes more than one message that is far from the next.
            if before.is_some() && here.get(1).is_some_and(|m| m.at - here[0].at > SHORT) {
                here = &here[1..];
            }
            let (from, to) = (here[0].at, here[here.len() - 1].at);
            if to - from < SHORT {
                continue;
            }
            // Single messages are a little off, so take the middle.
            let mut starts: Vec<_> = here.iter().map(|m| m.start).collect();
            let (_, start, _) = starts.select_nth_unstable(here.len() / 2);
            match self.sound.last_mut() {
                // Nothing was lost in between.
                Some(s) if same(s.start, *start) => s.last = to,
                // Nothing else was heard since the second of the message before.
                _ => {
                    let since = Pos(before.map_or(0, |b| (b.0 / EVERY + 1) * EVERY));
                    self.sound.push(Stretch { since, first: from, last: to, start: *start });
                }
            }
        }
        let starts: Vec<_> = self.sound.iter().map(|s| s.start).collect();
        let mut later = starts.iter();
        self.sound.retain(|s| {
            later.next();
            s.last - s.first >= LONG && later.clone().all(|l| s.start - *l < CLOSE)
        });
        // Before the first stretch, and if there is none, the times of the site count. But if chat nearly
        // agrees with them, it is more exact.
        self.start = match (self.sound.first_mut(), heard.first()) {
            (Some(s), _) if close(s.start, self.given) => {
                s.since = Pos(0);
                s.start
            }
            (None, Some(m)) if close(m.start, self.given) && heard.iter().all(|other| same(other.start, m.start)) => m.start,
            _ => self.given,
        };
    }

    /// Whether the latest message before this place says something else. Then the connection was failing, and
    /// this place can be off by what the video has lost.
    pub fn doubtful(&self, at: Pos) -> bool {
        let last = self.heard.range(..=at.0 / EVERY).next_back();
        last.is_some_and(|(_, m)| !close(m.start + m.at.0, self.clock(m.at)))
    }

    /// Whether chat tells when this place was broadcast.
    fn knows(&self, at: Pos) -> bool {
        let next = self.sound.partition_point(|s| s.first <= at);
        let Some(s) = self.sound[..next].last() else { return false };
        // A little further on it still does, unless something else was said since. One stray does not matter.
        let since = || self.heard.range(s.last.0 / EVERY..=at.0 / EVERY).count() - 1;
        at <= s.last
            || (at - s.last <= LONG && since() <= 1)
            || self.sound.get(next).is_some_and(|next| same(next.start, s.start))
    }

    /// Where else to look to find out whether chat can be believed here. Nothing if that is known.
    pub fn questions(&self, at: Pos) -> Vec<Pos> {
        if self.bias.is_none() || self.knows(at) {
            return vec![];
        }
        // Five to ten minutes away on either side, and the same places for all of these five minutes.
        let n = at.0.div_euclid(LONG);
        let places = [(n - 1) * LONG, ((n + 2) * LONG).min(self.len - 1)];
        places.into_iter().map(Pos).filter(|p| *p >= Pos(0) && !self.asked.contains(p)).collect()
    }
}

#[cfg(test)]
mod tests;
