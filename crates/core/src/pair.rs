//! Finds the other site's VOD of the same stream.
use crate::{
    api::{self, Net},
    link::{plausible, same_stream, twitch_guesses},
    model::*,
    time::Now,
    twitch, youtube,
};

/// The VOD on the page, and whose it is.
#[derive(Clone, Debug)]
pub enum Watching {
    Twitch(twitch::VideoInfo),
    YouTube(youtube::VideoInfo),
}

impl Watching {
    pub async fn open(net: &impl Net, platform: Platform, id: &str) -> Result<Self, String> {
        Ok(match platform {
            Platform::Twitch => Self::Twitch(api::twitch_video(net, id).await?),
            Platform::YouTube => Self::YouTube(api::youtube_video(net, id).await?),
        })
    }
    pub fn vod(&self) -> &Vod {
        match self {
            Self::Twitch(t) => &t.vod,
            Self::YouTube(y) => &y.vod,
        }
    }
    /// The Twitch name or YouTube channel id of the streamer.
    pub fn channel(&self) -> &str {
        match self {
            Self::Twitch(t) => &t.owner,
            Self::YouTube(y) => &y.channel,
        }
    }
}

/// The same stream on the other site.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The other site's VODs of it, and any more parts of it on Twitch.
    pub vods: Vec<Vod>,
    pub twitch_name: String,
    pub youtube_channel: String,
    /// The YouTube video was cut, so unless chat tells, its start is uncertain.
    pub unsure: bool,
}

/// `chosen` is a VOD the user linked by hand; `known` is the streamer's channel on the other site, if
/// it was found before.
pub async fn find(
    net: &impl Net,
    page: &Watching,
    chosen: Option<String>,
    known: Option<String>,
    now: Now,
) -> Result<Option<Found>, String> {
    match page {
        Watching::Twitch(t) => on_youtube(net, t, chosen, known, now).await,
        Watching::YouTube(y) => on_twitch(net, y, chosen, known).await,
    }
}

async fn on_youtube(
    net: &impl Net,
    page: &twitch::VideoInfo,
    chosen: Option<String>,
    known: Option<String>,
    now: Now,
) -> Result<Option<Found>, String> {
    let videos = match chosen {
        Some(id) => vec![api::youtube_video(net, &id).await.map_err(|e| format!("The linked video cannot be used: {e}."))?],
        None => search_youtube(net, page, known, now).await,
    };
    let Some(first) = videos.first() else { return Ok(None) };
    // The stream may continue in other Twitch VODs.
    let parts = twitch_parts(net, &page.owner, &first.vod).await;
    Ok(Some(Found {
        twitch_name: page.owner.clone(),
        youtube_channel: first.channel.clone(),
        unsure: videos.iter().any(|v| v.edited),
        vods: videos.into_iter().map(|v| v.vod).chain(parts).collect(),
    }))
}

/// Tries the channel found before, then links on the Twitch profile, then the same name on YouTube.
async fn search_youtube(net: &impl Net, page: &twitch::VideoInfo, known: Option<String>, now: Now) -> Vec<youtube::VideoInfo> {
    let links = page.youtube_links.iter().cloned().chain([format!("https://www.youtube.com/@{}", page.owner)]);
    let mut tried = vec![];
    for source in known.map(Ok).into_iter().chain(links.map(Err)) {
        let channel = match source {
            Ok(id) => Some(id),
            Err(url) => api::youtube_channel(net, &url).await,
        };
        let Some(c) = channel.filter(|c| !tried.contains(c)) else { continue };
        let found = matching_youtube(net, &c, &page.vod, now).await;
        if !found.is_empty() {
            return found;
        }
        tried.push(c);
    }
    vec![]
}

/// A channel's YouTube VODs recorded at the same time as `vod`.
async fn matching_youtube(net: &impl Net, channel: &str, vod: &Vod, now: Now) -> Vec<youtube::VideoInfo> {
    const DAY: i64 = 86_400_000;
    let mut token = None;
    // Most Twitch VODs vanish within 60 days, but some channels keep theirs for much longer.
    for _ in 0..15 {
        let Ok((list, next)) = api::youtube_streams(net, channel, token).await else { break };
        let likely: Vec<_> = list.iter().filter(|l| plausible(l, vod.start(), vod.end(), now)).collect();
        for group in likely.chunks(8) {
            let answers = api::join(group.iter().map(|l| api::youtube_video(net, &l.id))).await;
            let found: Vec<_> = answers.into_iter().flatten().filter(|i| same_stream(vod, &i.vod)).collect();
            if !found.is_empty() {
                return found;
            }
        }
        // Everything further down is older still.
        let past = list.last().is_some_and(|l| l.age.is_some_and(|(young, _)| now.ago(young) < vod.start() - DAY));
        if past || next.is_none() {
            break;
        }
        token = next;
    }
    vec![]
}

async fn on_twitch(
    net: &impl Net,
    page: &youtube::VideoInfo,
    chosen: Option<String>,
    known: Option<String>,
) -> Result<Option<Found>, String> {
    let found =
        |twitch_name: String, vods| Found { vods, twitch_name, youtube_channel: page.channel.clone(), unsure: page.edited };
    if let Some(id) = chosen {
        let t = api::twitch_video(net, &id).await.map_err(|e| format!("The linked VOD cannot be used: {e}."))?;
        let mut parts = twitch_parts(net, &t.owner, &page.vod).await;
        parts.retain(|v| v.id != t.vod.id);
        parts.push(t.vod);
        return Ok(Some(found(t.owner, parts)));
    }
    for name in known.into_iter().chain(twitch_guesses(&page.author, &page.description)) {
        let parts = twitch_parts(net, &name, &page.vod).await;
        if !parts.is_empty() {
            return Ok(Some(found(name, parts)));
        }
    }
    Ok(None)
}

/// A Twitch channel's VODs of the same stream as `vod`.
async fn twitch_parts(net: &impl Net, login: &str, vod: &Vod) -> Vec<Vod> {
    let mut all = api::twitch_videos(net, login).await;
    all.retain(|v| same_stream(v, vod));
    all
}
