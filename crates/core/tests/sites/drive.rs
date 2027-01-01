//! Runs the sync without a browser.
use std::{
    pin::pin,
    task::{Context, Poll, Waker},
};
use vcc_core::{api::*, feed::*, *};

/// Runs something that never has to wait, since its answers come at once.
pub fn now_or_never<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("had to wait"),
    }
}

/// Loads one site's chat around a moment, as the panel does. `pause` waits for some milliseconds.
pub async fn load_chat(
    net: &impl Net,
    feed: &mut Feed,
    b: &mut Broadcast,
    store: &mut Store,
    clock: Clock,
    pause: impl Fn(i64),
) -> Result<(), String> {
    let (mut token, mut no_chat, mut now) = (None, vec![], Now(0));
    for _ in 0..200 {
        let Some(req) = feed.plan(b, store, clock, now, &no_chat) else {
            if feed.retry_at <= now {
                return Ok(());
            }
            if now >= Now(14_000) {
                return Err(feed.error.clone().unwrap_or_default());
            }
            pause(feed.retry_at - now);
            now = feed.retry_at;
            continue;
        };
        match chat(net, &req, &mut token).await {
            Ok(Some(pages)) => feed.apply(&req, pages, b, store, now),
            Ok(None) => {
                no_chat.push(req.vod.clone());
                feed.restart();
            }
            Err(e) => feed.fail(&req, e, now),
        }
    }
    Err("the chat never finishes loading".into())
}
