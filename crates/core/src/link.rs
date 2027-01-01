//! Links pasted by the user, and working out the same streamer's other channel.
use crate::{
    model::*,
    time::{Clock, Now},
    youtube::Listed,
};

/// Reads a VOD link from either site.
pub fn parse_vod_link(s: &str) -> Option<(Platform, String)> {
    let s = s.trim();
    let s = s.strip_prefix("https://").or(s.strip_prefix("http://")).unwrap_or(s);
    let (host, rest) = s.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").or(host.strip_prefix("m.")).unwrap_or(&host);
    let (path, query) = rest.split_once(['?', '#']).unwrap_or((rest, ""));
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match host {
        "twitch.tv" => {
            let id = match parts[..] {
                ["videos", id] | [_, "v" | "video" | "videos", id] => id,
                _ => return None,
            };
            id.bytes().all(|b| b.is_ascii_digit()).then(|| (Platform::Twitch, id.into()))
        }
        "youtube.com" | "youtu.be" => {
            let id = match parts[..] {
                ["watch"] => query.split('&').find_map(|p| p.strip_prefix("v="))?,
                ["live" | "embed", id] => id,
                [id] if host == "youtu.be" => id,
                _ => return None,
            };
            let ok = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            ok.then(|| (Platform::YouTube, id.into()))
        }
        _ => None,
    }
}

/// Twitch names worth trying for a YouTube channel: one matching its name, then links in the
/// description. Callers must confirm with overlapping stream times.
pub fn twitch_guesses(author: &str, description: &str) -> Vec<String> {
    let clean = |s: &str| -> String {
        s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>().to_lowercase()
    };
    let mut out = vec![author.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>().to_lowercase()];
    let lower = description.to_lowercase();
    out.extend(lower.split("twitch.tv/").skip(1).map(clean));
    let mut seen = vec![];
    out.retain(|s| {
        s.len() >= 3 && !["videos", "directory"].contains(&s.as_str()) && !seen.contains(s) && {
            seen.push(s.clone());
            true
        }
    });
    out.truncate(4);
    out
}

/// Milliseconds two VODs were being recorded at the same time.
pub fn overlap(a: &Vod, b: &Vod) -> i64 {
    (a.end().min(b.end()) - a.start().max(b.start())).max(0)
}

/// Same stream? Most of the shorter one must fall inside the longer.
pub fn same_stream(a: &Vod, b: &Vod) -> bool {
    overlap(a, b) * 10 >= a.time.len.min(b.time.len) * 8 && overlap(a, b) > 0
}

/// Could a listed YouTube video be from `start..end`? Its age text is coarse, so allow slack.
pub fn plausible(l: &Listed, start: Clock, end: Clock, now: Now) -> bool {
    const DAY: i64 = 86_400_000;
    l.age.is_none_or(|(young, old)| {
        let slack = DAY + (old - young) / 4;
        now.ago(old + slack) <= end && now.ago(young - slack) >= start
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Pos;
    use Platform::*;

    #[test]
    fn links() {
        for (s, want) in [
            ("https://www.twitch.tv/videos/2974036618?t=2h0m0s", Some((Twitch, "2974036618"))),
            ("twitch.tv/cohhcarnage/v/123", Some((Twitch, "123"))),
            ("https://www.youtube.com/watch?t=5&v=lDqR9cHtAH8", Some((YouTube, "lDqR9cHtAH8"))),
            (" https://youtu.be/lDqR9cHtAH8?si=x ", Some((YouTube, "lDqR9cHtAH8"))),
            ("https://www.youtube.com/live/lDqR9cHtAH8", Some((YouTube, "lDqR9cHtAH8"))),
            ("https://www.twitch.tv/cohhcarnage", None),
            ("https://evil.example/videos/1", None),
            ("https://youtu.be/short", None),
            ("https://youtu.be/a_b-c_d-e_f", Some((YouTube, "a_b-c_d-e_f"))),
            ("https://youtu.be/a_b-c_d-e.f", None),
            ("https://www.youtube.com/lDqR9cHtAH8", None),
        ] {
            assert_eq!(parse_vod_link(s), want.map(|(p, i)| (p, i.to_string())), "{s}");
        }
    }

    #[test]
    fn guesses() {
        let g = twitch_guesses("Pirate Software", "Live: https://www.twitch.tv/PirateSoftware?x and twitch.tv/FerretSoftware!");
        assert_eq!(g, ["piratesoftware", "ferretsoftware"]);
    }

    #[test]
    fn streams_match_by_time() {
        let yt = vod(YouTube, "y", 0, 4227);
        assert!(same_stream(&yt, &vod(Twitch, "part", 1675, 560)));
        assert!(!same_stream(&yt, &vod(Twitch, "next day", 86_400, 4000)));
        assert!(!same_stream(&yt, &vod(Twitch, "brushes past", 4000, 9000)));
        let long = vod(YouTube, "y", 0, 1000);
        for (start, same) in [(900, true), (920, true), (921, false), (950, false)] {
            assert_eq!(same_stream(&long, &vod(Twitch, "100 s", start, 100)), same, "{start}");
        }
        assert!(!same_stream(&long, &vod(Twitch, "empty", 500, 0)));
    }

    #[test]
    fn links_to_pages_are_understood() {
        for (p, id) in [(Twitch, "123"), (YouTube, "a_b-c_d-e_f")] {
            assert_eq!(parse_vod_link(&page_url(p, id, Pos(3_723_000))), Some((p, id.into())));
        }
        assert_eq!(page_url(Twitch, "1", Pos(3_723_000)), "https://www.twitch.tv/videos/1?t=1h2m3s");
        assert_eq!(page_url(YouTube, "a", Pos(-5)), "https://www.youtube.com/watch?v=a&t=0s");
    }

    #[test]
    fn age_filter() {
        const D: i64 = 86_400_000;
        let (now, day) = (Now(100 * D), |d: i64| Clock(d * D));
        let l = |a, b| Listed { id: String::new(), age: Some((a * D, b * D)) };
        assert!(plausible(&l(1, 2), day(98), day(98) + 1, now));
        assert!(!plausible(&l(1, 2), day(80), day(80) + 1, now));
        // "2 weeks ago" can mean up to 21 days; allow nearly 3 more on either side.
        for (age, fits) in [(11, false), (12, true), (23, true), (24, false)] {
            assert_eq!(plausible(&l(14, 21), day(100 - age), day(100 - age) + 1, now), fits, "{age} days");
        }
        assert!(plausible(&Listed { id: String::new(), age: None }, day(0), day(1), now));
    }
}
