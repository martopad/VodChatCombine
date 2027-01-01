//! Community emotes from 7TV, BetterTTV and FrankerFaceZ: words that chat shows as pictures.
use crate::model::Span;
use serde_json::Value;
use std::collections::HashMap;

pub type Emotes = HashMap<String, String>;

pub fn urls(twitch_user_id: &str) -> Vec<String> {
    let mut v = vec![
        "https://7tv.io/v3/emote-sets/global".into(),
        "https://api.betterttv.net/3/cached/emotes/global".into(),
        "https://api.frankerfacez.com/v1/set/global".into(),
    ];
    if twitch_user_id.bytes().all(|b| b.is_ascii_digit()) && !twitch_user_id.is_empty() {
        v.push(format!("https://api.frankerfacez.com/v1/room/id/{twitch_user_id}"));
        v.push(format!("https://api.betterttv.net/3/cached/users/twitch/{twitch_user_id}"));
        v.push(format!("https://7tv.io/v3/users/twitch/{twitch_user_id}"));
    }
    v
}

/// Adds whatever emotes a response from any of the three services contains.
pub fn add(map: &mut Emotes, j: &Value) {
    let id_ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
    // 7TV: {emotes:[{id,name}]} or {emote_set:{emotes:[..]}}
    for set in [j, &j["emote_set"]] {
        for e in set["emotes"].as_array().into_iter().flatten() {
            if let (Some(id), Some(n)) = (e["id"].as_str().filter(|s| id_ok(s)), e["name"].as_str()) {
                map.insert(n.into(), format!("https://cdn.7tv.app/emote/{id}/2x.webp"));
            }
        }
    }
    // BetterTTV: [{id,code}] or {channelEmotes:[..],sharedEmotes:[..]}
    for list in [j, &j["channelEmotes"], &j["sharedEmotes"]] {
        for e in list.as_array().into_iter().flatten() {
            if let (Some(id), Some(n)) = (e["id"].as_str().filter(|s| id_ok(s)), e["code"].as_str()) {
                map.insert(n.into(), format!("https://cdn.betterttv.net/emote/{id}/2x"));
            }
        }
    }
    // FrankerFaceZ: {sets:{"1":{emoticons:[{id,name}]}}}
    for set in j["sets"].as_object().into_iter().flatten().map(|(_, s)| s) {
        for e in set["emoticons"].as_array().into_iter().flatten() {
            if let (Some(id), Some(n)) = (e["id"].as_i64(), e["name"].as_str()) {
                map.insert(n.into(), format!("https://cdn.frankerfacez.com/emote/{id}/2"));
            }
        }
    }
}

/// Replaces whole words that are emotes.
pub fn apply(body: &[Span], map: &Emotes) -> Vec<Span> {
    let mut out = vec![];
    for span in body {
        let Span::Text(t) = span else {
            out.push(span.clone());
            continue;
        };
        let mut plain = String::new();
        for piece in t.split_inclusive(' ') {
            let word = piece.trim_end_matches(' ');
            if let Some(url) = map.get(word) {
                if !plain.is_empty() {
                    out.push(Span::Text(std::mem::take(&mut plain)));
                }
                out.push(Span::Image { url: url.clone(), name: word.into() });
                plain.push_str(&piece[word.len()..]);
            } else {
                plain.push_str(piece);
            }
        }
        if !plain.is_empty() {
            out.push(Span::Text(plain));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn loads_all_three_and_replaces_whole_words() {
        let mut m = Emotes::new();
        add(&mut m, &json!({"emote_set":{"emotes":[{"id":"01ABC","name":"SteerR"}]}}));
        add(&mut m, &json!([{"id":"54fa","code":":tf:"}]));
        add(&mut m, &json!({"sets":{"3":{"emoticons":[{"id":28136,"name":"LilZ"}]}}}));
        assert_eq!(m.len(), 3);
        let t = |s: &str| Span::Text(s.into());
        let out = apply(&[t("go SteerR now SteerRx :tf:")], &m);
        assert_eq!(out[0], t("go "));
        assert!(matches!(&out[1], Span::Image { name, .. } if name == "SteerR"));
        assert_eq!(out[2], t(" now SteerRx "));
        assert!(matches!(&out[3], Span::Image { url, .. } if url.contains("betterttv")));
        assert_eq!(apply(&[t("SteerR")], &m).len(), 1, "no empty text around it");
    }

    #[test]
    fn ids_cannot_change_the_address() {
        let mut m = Emotes::new();
        for id in ["", "../x", "a?b"] {
            add(&mut m, &json!({"emotes":[{"id":id,"name":"a"}]}));
            add(&mut m, &json!([{"id":id,"code":"b"}]));
        }
        assert!(m.is_empty());
        assert_eq!(urls("123").len(), 6);
        assert!(urls("123")[3..].iter().all(|u| u.ends_with("/123")));
        for bad in ["", "1/2"] {
            assert_eq!(urls(bad).len(), 3, "only the emotes that work everywhere");
        }
    }
}
