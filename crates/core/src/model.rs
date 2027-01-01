use crate::time::{Clock, Pos};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Twitch,
    YouTube,
}

impl Platform {
    pub fn other(self) -> Self {
        match self {
            Self::Twitch => Self::YouTube,
            Self::YouTube => Self::Twitch,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Twitch => "Twitch",
            Self::YouTube => "YouTube",
        }
    }
}

/// Where a VOD's start time came from. Later variants are more trustworthy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StartSource {
    /// From the video's metadata; good to a second or two if the video was not edited.
    Metadata,
    /// From chat timestamps.
    Chat,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vod {
    pub platform: Platform,
    pub id: String,
    pub title: String,
    /// When its position 0 was broadcast.
    pub start: Clock,
    pub len: i64,
    /// What Twitch has silenced; sorted, neighbours merged.
    pub muted: Vec<Range<Pos>>,
    pub source: StartSource,
}

impl Vod {
    pub fn end(&self) -> Clock {
        self.start + self.len
    }
    /// When this place in the video was broadcast.
    pub fn clock(&self, pos: Pos) -> Clock {
        self.start + pos.0
    }
    /// Where in the video this moment is. Check with `contains` whether there is a video of it.
    pub fn pos(&self, clock: Clock) -> Pos {
        Pos(clock - self.start)
    }
    pub fn contains(&self, pos: Pos) -> bool {
        (0..self.len).contains(&pos.0)
    }
    /// Link to the normal page at a position.
    pub fn url(&self, pos: Pos) -> String {
        page_url(self.platform, &self.id, pos)
    }
}

pub fn page_url(platform: Platform, id: &str, pos: Pos) -> String {
    let s = pos.whole_secs();
    match platform {
        Platform::Twitch => {
            format!("https://www.twitch.tv/videos/{id}?t={}h{}m{}s", s / 3600, s / 60 % 60, s % 60)
        }
        Platform::YouTube => format!("https://www.youtube.com/watch?v={id}&t={s}s"),
    }
}

/// One stream: every VOD of it on either platform, placed on the clock.
#[derive(Clone, Debug, Default)]
pub struct Broadcast {
    pub vods: Vec<Vod>,
    /// User's fine-tuning: how much further into the YouTube video the same moment is.
    pub nudge: i64,
}

impl Broadcast {
    pub fn get(&self, platform: Platform, id: &str) -> Option<&Vod> {
        self.vods.iter().find(|v| v.platform == platform && v.id == id)
    }
    pub fn get_mut(&mut self, platform: Platform, id: &str) -> Option<&mut Vod> {
        self.vods.iter_mut().find(|v| v.platform == platform && v.id == id)
    }
    pub fn has(&self, platform: Platform) -> bool {
        self.vods.iter().any(|v| v.platform == platform)
    }
    fn shift(&self, platform: Platform) -> i64 {
        if platform == Platform::YouTube { self.nudge } else { 0 }
    }
    /// The moment shown at this position of a VOD.
    pub fn clock(&self, platform: Platform, id: &str, pos: Pos) -> Option<Clock> {
        Some(self.get(platform, id)?.clock(pos) - self.shift(platform))
    }
    /// The VOD and position showing this moment, or None if that platform has no video of it.
    pub fn locate(&self, platform: Platform, clock: Clock) -> Option<(&Vod, Pos)> {
        self.vods.iter().filter(|v| v.platform == platform).find_map(|v| {
            let pos = v.pos(clock + self.shift(platform));
            v.contains(pos).then_some((v, pos))
        })
    }
}

/// A piece of a message: text, or an image with its text name.
#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Text(String),
    Image { url: String, name: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Badge {
    /// Looked up in the Twitch badge list.
    Twitch {
        set: String,
        version: String,
    },
    Image {
        url: String,
        name: String,
    },
    /// A role with no image, such as YouTube's moderator.
    Role(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Normal,
    /// Money or memberships; the text is a headline like "$5.00".
    Highlight(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMsg {
    pub clock: Clock,
    pub platform: Platform,
    pub id: String,
    pub author: String,
    pub color: Option<String>,
    pub badges: Vec<Badge>,
    pub body: Vec<Span>,
    pub kind: Kind,
}

/// One response worth of chat. `lo`/`hi` are the first and last positions in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub msgs: Vec<ChatMsg>,
    pub lo: Pos,
    pub hi: Pos,
    pub more: bool,
    /// Start of the VOD as implied by this page's timestamps.
    pub start: Option<Clock>,
}

#[cfg(test)]
pub(crate) fn vod(platform: Platform, id: &str, start_s: i64, len_s: i64) -> Vod {
    Vod {
        platform,
        id: id.into(),
        title: String::new(),
        start: Clock(start_s * 1000),
        len: len_s * 1000,
        muted: vec![],
        source: StartSource::Chat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::*;

    /// The real case from 31 December: one YouTube VOD over five Twitch VODs.
    #[test]
    fn split_stream_maps_to_the_right_part() {
        let parts = [(-69, 1380), (1325, 340), (1675, 560), (2256, 720), (2993, 1250)];
        let mut vods = vec![vod(YouTube, "yt", 0, 4227)];
        vods.extend(parts.iter().enumerate().map(|(i, p)| vod(Twitch, &i.to_string(), p.0, p.1)));
        let b = Broadcast { vods, nudge: 0 };
        let at = |s: i64| {
            let clock = b.clock(YouTube, "yt", Pos(s * 1000)).unwrap();
            b.locate(Twitch, clock).map(|(v, p)| (v.id.as_str(), p.whole_secs()))
        };
        assert_eq!(at(0), Some(("0", 69)));
        assert_eq!(at(1315), None, "gap between two parts");
        assert_eq!(at(2000), Some(("2", 325)));
        assert_eq!(at(4000), Some(("4", 1007)));
        assert!(b.has(Twitch) && b.has(YouTube));
        let only = Broadcast { vods: vec![vod(YouTube, "yt", 0, 1)], nudge: 0 };
        assert!(only.has(YouTube) && !only.has(Twitch));
        // Twitch started first, so YouTube has nothing for its opening minute.
        assert!(b.locate(YouTube, b.clock(Twitch, "0", Pos(10_000)).unwrap()).is_none());
    }

    #[test]
    fn nudge_moves_youtube_only_and_round_trips() {
        let b = Broadcast { vods: vec![vod(Twitch, "t", 100, 1000), vod(YouTube, "y", 98, 1000)], nudge: 500 };
        let clock = b.clock(Twitch, "t", Pos(50_000)).unwrap();
        let (y, pos) = b.locate(YouTube, clock).unwrap();
        assert_eq!(pos, Pos(52_500));
        assert_eq!(b.clock(YouTube, &y.id, pos), Some(clock));
    }
}
