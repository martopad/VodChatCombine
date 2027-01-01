//! Questions to the two sites. How they travel is up to the caller, so that tests can answer them.
use crate::{feed::Request, model::*, twitch, youtube};
use serde_json::{Value, json};
use std::{pin::Pin, task::Poll};

/// A request to one of the sites.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub url: String,
    /// Sent as the Client-ID header.
    pub client_id: Option<&'static str>,
    /// Sent as JSON with POST. Without it, this is a GET.
    pub body: Option<Value>,
}

/// Gets answers. The panel uses the browser for this.
pub trait Net {
    fn ask(&self, ask: Ask) -> impl Future<Output = Result<Value, String>>;
}

async fn gql(net: &impl Net, body: Value) -> Result<Value, String> {
    net.ask(Ask { url: twitch::URL.into(), client_id: Some(twitch::CLIENT_ID), body: Some(body) }).await
}
async fn yt(net: &impl Net, endpoint: &str, body: Value) -> Result<Value, String> {
    net.ask(Ask { url: youtube::url(endpoint), client_id: None, body: Some(body) }).await
}

pub async fn twitch_video(net: &impl Net, id: &str) -> Result<twitch::VideoInfo, String> {
    let gone = || "this VOD is not available".to_string();
    twitch::parse_video(&gql(net, twitch::video_query(id).ok_or_else(gone)?).await?).ok_or_else(gone)
}
/// A channel's recent VODs; none if the channel does not exist.
pub async fn twitch_videos(net: &impl Net, login: &str) -> Vec<Vod> {
    match twitch::videos_query(login) {
        Some(q) => gql(net, q).await.map(|j| twitch::parse_videos(&j)).unwrap_or_default(),
        None => vec![],
    }
}
pub async fn badges(net: &impl Net, login: &str) -> Option<twitch::Badges> {
    Some(twitch::parse_badges(&gql(net, twitch::badges_query(login)?).await.ok()?))
}

pub async fn youtube_video(net: &impl Net, id: &str) -> Result<youtube::VideoInfo, String> {
    let j = yt(net, "player", youtube::body(json!({ "videoId": id }))).await?;
    youtube::parse_player(&j).ok_or("this is not a finished stream".into())
}
/// The channel id behind a link to a channel.
pub async fn youtube_channel(net: &impl Net, url: &str) -> Option<String> {
    let j = yt(net, "navigation/resolve_url", youtube::body(json!({ "url": url }))).await.ok()?;
    youtube::parse_channel_id(&j)
}
/// One page of a channel's past streams. `token`: from the page before.
pub async fn youtube_streams(
    net: &impl Net,
    channel: &str,
    token: Option<String>,
) -> Result<(Vec<youtube::Listed>, Option<String>), String> {
    let body = match token {
        Some(t) => youtube::body(json!({ "continuation": t })),
        None => youtube::streams_body(channel),
    };
    Ok(youtube::parse_streams(&yt(net, "browse", body).await?))
}
/// The token that opens a video's chat; None if it has no chat replay.
async fn youtube_continuation(net: &impl Net, id: &str) -> Result<Option<String>, String> {
    let j = yt(net, "next", youtube::body(json!({ "videoId": id }))).await?;
    if !j["contents"].is_object() {
        return Err("unreadable answer".into());
    }
    Ok(youtube::parse_continuation(&j))
}

/// Ok(None) if the video has no chat replay. `token` is kept between requests for the same video.
pub async fn chat(net: &impl Net, req: &Request, token: &mut Option<String>) -> Result<Option<Vec<Page>>, String> {
    let pages = match req.platform {
        Platform::Twitch => {
            let query = twitch::chat_query(&req.vod, &req.positions).ok_or("this VOD is not available")?;
            twitch::parse_chat(&gql(net, query).await?, req.positions.len())?
        }
        Platform::YouTube => {
            if token.is_none() {
                *token = youtube_continuation(net, &req.vod).await?;
            }
            let Some(t) = token else { return Ok(None) };
            let places = req.positions.iter().map(|p| yt(net, "live_chat/get_live_chat_replay", youtube::chat_body(t, *p)));
            join(places).await.into_iter().map(|j| youtube::parse_chat(&j?)).collect::<Result<_, _>>()?
        }
    };
    Ok(Some(pages))
}

/// Waits for several requests made at the same time.
pub async fn join<T>(tasks: impl IntoIterator<Item = impl Future<Output = T>>) -> Vec<T> {
    let mut tasks: Vec<(Pin<Box<_>>, Option<T>)> = tasks.into_iter().map(|t| (Box::pin(t), None)).collect();
    std::future::poll_fn(|cx| {
        for (task, done) in tasks.iter_mut().filter(|(_, done)| done.is_none()) {
            if let Poll::Ready(v) = task.as_mut().poll(cx) {
                *done = Some(v);
            }
        }
        if tasks.iter().all(|(_, done)| done.is_some()) { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    tasks.into_iter().filter_map(|(_, done)| done).collect()
}
