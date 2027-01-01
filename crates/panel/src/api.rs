//! Questions to the two sites, and finding the other site's VOD of the same stream.
use crate::browser::{fetch, now};
use serde_json::{Value, json};
use vcc_core::{feed::Request, *};

async fn gql(body: &Value) -> Result<Value, String> {
    fetch(twitch::URL, Some(twitch::CLIENT_ID), Some(body)).await
}
async fn yt(endpoint: &str, body: Value) -> Result<Value, String> {
    fetch(&youtube::url(endpoint), None, Some(&body)).await
}

pub async fn twitch_video(id: &str) -> Result<twitch::VideoInfo, String> {
    twitch::parse_video(&gql(&twitch::video_query(id)).await?).ok_or("this VOD is not available".into())
}
pub async fn twitch_videos(login: &str) -> Vec<Vod> {
    match twitch::videos_query(login) {
        Some(q) => gql(&q).await.map(|j| twitch::parse_videos(&j)).unwrap_or_default(),
        None => vec![],
    }
}
pub async fn badges(login: &str) -> Option<twitch::Badges> {
    Some(twitch::parse_badges(&gql(&twitch::badges_query(login)?).await.ok()?))
}
pub async fn youtube_video(id: &str) -> Result<youtube::VideoInfo, String> {
    let j = yt("player", youtube::body(json!({ "videoId": id }))).await?;
    youtube::parse_player(&j).ok_or("this is not a finished stream".into())
}
pub async fn youtube_channel(url: &str) -> Option<String> {
    let j = yt("navigation/resolve_url", youtube::body(json!({ "url": url }))).await.ok()?;
    youtube::parse_channel_id(&j)
}
/// Ok(None) if the video has no chat replay.
pub async fn youtube_continuation(id: &str) -> Result<Option<String>, String> {
    let j = yt("next", youtube::body(json!({ "videoId": id }))).await?;
    if !j["contents"].is_object() {
        return Err("unreadable answer".into());
    }
    Ok(youtube::parse_continuation(&j))
}

pub async fn chat(req: &Request, continuation: Option<&str>) -> Result<Vec<Page>, String> {
    match req.platform {
        Platform::Twitch => twitch::parse_chat(&gql(&twitch::chat_query(&req.vod, &req.positions)).await?, req.positions.len()),
        Platform::YouTube => {
            let c = continuation.ok_or("no chat")?;
            let j = yt("live_chat/get_live_chat_replay", youtube::chat_body(c, req.positions[0])).await?;
            Ok(vec![youtube::parse_chat(&j)?])
        }
    }
}

/// A channel's YouTube VODs recorded at the same time as `vod`.
pub async fn matching_youtube(channel: &str, vod: &Vod) -> Vec<youtube::VideoInfo> {
    let mut body = youtube::streams_body(channel);
    let mut found: Vec<youtube::VideoInfo> = vec![];
    // Most Twitch VODs vanish within 60 days, but some channels keep theirs for much longer.
    for _ in 0..15 {
        let Ok(j) = yt("browse", body).await else { break };
        let (list, next) = youtube::parse_streams(&j);
        let likely: Vec<String> =
            list.iter().filter(|l| link::plausible(l, vod.start, vod.end(), now())).map(|l| l.id.clone()).collect();
        for group in likely.chunks(8) {
            let answers = join(group.iter().map(|id| youtube_video(id)).collect()).await;
            found.extend(answers.into_iter().flatten().filter(|i| link::same_stream(vod, &i.vod)));
            if !found.is_empty() {
                return found;
            }
        }
        // Everything further down is older still.
        let past = list.last().is_some_and(|l| l.age.is_some_and(|(young, _)| now() - young < vod.start - 86_400_000));
        match next {
            Some(token) if !past => body = youtube::body(json!({ "continuation": token })),
            _ => break,
        }
    }
    found
}

/// Waits for several requests made at the same time.
pub async fn join<T: 'static>(tasks: Vec<impl Future<Output = T>>) -> Vec<T> {
    use std::{pin::Pin, task::Poll};
    let mut tasks: Vec<Pin<Box<_>>> = tasks.into_iter().map(Box::pin).collect();
    let mut done: Vec<Option<T>> = tasks.iter().map(|_| None).collect();
    std::future::poll_fn(move |cx| {
        for (t, d) in tasks.iter_mut().zip(&mut done) {
            if d.is_none() {
                if let Poll::Ready(v) = t.as_mut().poll(cx) {
                    *d = Some(v);
                }
            }
        }
        if done.iter().all(Option::is_some) {
            Poll::Ready(done.iter_mut().filter_map(Option::take).collect())
        } else {
            Poll::Pending
        }
    })
    .await
}
