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

/// Loads one site's chat around a moment, as the panel does.
pub async fn load_chat(
    net: &impl Net,
    feed: &mut Feed,
    b: &mut Broadcast,
    store: &mut Store,
    clock: Clock,
) -> Result<(), String> {
    let (mut token, mut no_chat) = (None, vec![]);
    for _ in 0..200 {
        let Some(req) = feed.plan(b, store, clock, Now(0), &no_chat) else { return Ok(()) };
        match chat(net, &req, &mut token).await? {
            Some(pages) => feed.apply(&req, pages, b, store),
            None => {
                no_chat.push(req.vod.clone());
                feed.restart();
            }
        }
    }
    Err("the chat never finishes loading".into())
}
