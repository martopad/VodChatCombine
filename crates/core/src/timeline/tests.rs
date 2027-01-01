use super::*;
use proptest::prelude::*;

const MIN: i64 = 60_000;

/// A video of ten hours that began at 0, going by the times of the site.
fn video(bias: i64) -> Timeline {
    Timeline::new(Clock(0), 600 * MIN, Some(bias))
}
/// Messages from `minutes`, one every 20 seconds, which put the start of the video at `start`.
fn steady(minutes: std::ops::Range<i64>, start: i64) -> impl Iterator<Item = (Pos, Clock)> {
    (minutes.start * 3..minutes.end * 3).map(move |i| Pos(i * 20_000 + 1)).map(move |p| (p, Clock(p.0 + start)))
}
/// When position 0 was broadcast, going by this minute of the video.
fn start(t: &Timeline, minute: i64) -> i64 {
    t.clock(Pos(minute * MIN)).0 - minute * MIN
}

/// A real stream whose connection failed after 43 minutes, and again in its next video. Seconds into the
/// video, and where chat puts its start, in tenths of a second after the times of the site.
#[rustfmt::skip]
const FIRST: [(i64, i64); 83] = [
    (1552, 23), (1587, 21), (1610, 21), (1627, 21), (1632, 21), (1645, 27), (1683, 21), (1694, 21), (1702, 21), (1719, 21),
    (1729, 21), (1755, 21), (1768, 21), (1773, 21), (1793, 22), (1811, 21), (1823, 21), (1832, 21), (1849, 21), (1856, 21),
    (1866, 21), (1915, 23), (1925, 21), (1931, 21), (1941, 24), (1950, 22), (1961, 21), (1990, 21), (1997, 21), (2001, 22),
    (2035, 21), (2043, 22), (2058, 21), (2062, 21), (2076, 25), (2082, 20), (2095, 21), (2100, 22), (2112, 21), (2136, 21),
    (2152, 21), (2166, 28), (2177, 28), (2187, 26), (2215, 30), (2222, 30), (2242, 30), (2251, 23), (2294, 30), (2320, 21),
    (2347, 28), (2351, 32), (2362, 26), (2376, 38), (2383, 26), (2403, 39), (2455, 23), (2499, 33), (2501, 36), (2515, 27),
    (2526, 21), (2539, 22), (2659, 285), (2663, 291), (2670, 305), (2684, 316), (2694, 330), (2708, 369), (2713, 376),
    (2722, 374), (2740, 381), (2771, 379), (2785, 388), (2810, 401), (2814, 402), (2828, 423), (2831, 444), (2850, 478),
    (2853, 491), (2860, 515), (2871, 545), (2880, 563), (2891, 648),
];
#[rustfmt::skip]
const NEXT: [(i64, i64); 165] = [
    (18, 76), (25, 80), (37, 66), (41, 71), (51, 61), (69, 49), (81, 38), (94, 44), (101, 53), (111, 33), (121, 44),
    (137, 83), (140, 88), (153, 97), (161, 112), (176, 156), (189, 176), (190, 176), (211, 256), (230, 358), (230, 358),
    (240, 405), (251, 461), (267, 525), (275, 569), (285, 627), (296, 652), (311, 716), (322, 720), (333, 716), (347, 691),
    (356, 680), (385, 624), (394, 613), (402, 600), (414, 578), (433, 546), (462, 504), (476, 470), (489, 448), (494, 439),
    (502, 427), (538, 483), (565, 613), (596, 833), (610, 918), (622, 998), (633, 1045), (641, 1055), (651, 1075),
    (726, 955), (756, 895), (768, 874), (772, 864), (787, 832), (807, 798), (813, 783), (825, 768), (851, 677), (871, 633),
    (887, 598), (908, 575), (913, 573), (929, 617), (933, 629), (940, 649), (964, 759), (983, 826), (997, 910), (1011, 971),
    (1024, 1023), (1036, 1091), (1053, 1103), (1096, 1012), (1102, 998), (1196, 778), (1210, 748), (1254, 644), (1262, 628),
    (1271, 605), (1326, 478), (1365, 386), (1394, 336), (1421, 350), (1442, 358), (1468, 353), (1471, 349), (1485, 342),
    (1494, 343), (1504, 345), (1511, 347), (1526, 328), (1532, 328), (1548, 327), (1557, 330), (1561, 328), (1572, 327),
    (1581, 327), (1596, 327), (1603, 328), (1612, 327), (1638, 326), (1648, 327), (1655, 327), (1712, 327), (1731, 327),
    (1743, 327), (1754, 327), (1762, 326), (1791, 326), (1805, 327), (1822, 326), (1848, 327), (1879, 326), (1881, 330),
    (1901, 327), (1915, 326), (1927, 328), (1942, 327), (1962, 327), (1975, 327), (1980, 327), (2029, 327), (2035, 327),
    (2054, 327), (2062, 327), (2078, 327), (2084, 327), (2091, 327), (2107, 327), (2119, 327), (2122, 327), (2138, 327),
    (2147, 326), (2153, 327), (2168, 327), (2223, 327), (2234, 326), (2323, 327), (2333, 327), (2348, 327), (2362, 327),
    (2382, 327), (2399, 326), (2407, 327), (2433, 326), (2445, 327), (2463, 327), (2493, 327), (2553, 327), (2592, 327),
    (2618, 327), (2640, 327), (2645, 327), (2677, 327), (2694, 327), (2725, 327), (2735, 327), (2775, 327), (2788, 327),
    (2791, 327), (2801, 326), (2822, 327), (2845, 327), (2872, 326),
];

#[test]
fn stays_right_when_the_connection_fails() {
    let load = |len: i64, trace: &[(i64, i64)]| {
        let mut t = Timeline::new(Clock(0), len * 1_000, Some(1_200));
        // In pages, as it comes from YouTube.
        for page in trace.chunks(50) {
            t.hear(&[], page.iter().map(|(s, tenths)| (Pos(s * 1_000), Clock(s * 1_000 + tenths * 100))));
        }
        t
    };
    let (first, next) = (load(2_893, &FIRST), load(19_652, &NEXT));
    // How much later the start is than by the times of the site: measured by matching the sound of the two
    // videos at these seconds, and how far the result may be from it.
    for (t, second, truth, off) in [
        (&first, 1_200, 3_750, 500),
        (&first, 2_700, 3_770, 500),
        (&next, 146, 680, 700),
        (&next, 784, 600, 700),
        (&next, 1_256, 4_590, 4_600), // where it was lost cannot be seen
        (&next, 1_799, 34_400, 600),
        (&next, 8_298, 34_420, 600),
    ] {
        let found = t.clock(Pos(second * 1_000)).0 - second * 1_000;
        assert!((found - truth).abs() <= off, "{second} s: {found} instead of {truth}");
    }
    // It says so where chat is of no use, and only there.
    for (t, trouble) in [(&first, 2_659..2_893), (&next, 18..1_526)] {
        let doubtful: Vec<_> = (0..t.len / 1_000).filter(|s| t.doubtful(Pos(s * 1_000))).collect();
        assert!(doubtful.iter().all(|s| trouble.contains(s)), "{doubtful:?}");
        assert!(doubtful.len() as i64 > (trouble.end - trouble.start) * 8 / 10, "{}", doubtful.len());
    }
}

#[test]
fn goes_by_chat_where_it_says_the_same_for_five_minutes() {
    for (minutes, start_by_chat) in [(5, 0), (6, 3_200)] {
        let mut t = video(1_200);
        t.hear(&[], steady(60..60 + minutes, 2_000));
        // Too short, but close enough to what the site says.
        assert_eq!(start(&t, 60), 3_200);
        t.hear(&[], steady(60 + minutes..60 + 2 * minutes, 90_000 + minutes));
        assert_eq!(start(&t, 60), start_by_chat, "{minutes} minutes, then something else");
    }
    // Twitch's chat cannot tell.
    let mut t = Timeline::new(Clock(0), 600 * MIN, None);
    t.hear(&[], steady(0..60, 2_000));
    assert_eq!((start(&t, 30), t.questions(Pos(0))), (0, vec![]));
}

#[test]
fn a_lost_piece_moves_only_what_follows() {
    let mut t = video(0);
    t.hear(&[], steady(0..30, 1_000).chain(steady(40..60, 31_000)));
    // Nothing was heard in between. It could have been anywhere there.
    let lost = 29 * MIN + 41_000;
    for (pos, expected) in [(0, 1_000), (20 * MIN, 1_000), (lost - 1, 1_000), (lost, 31_000), (500 * MIN, 31_000)] {
        assert_eq!(t.clock(Pos(pos)).0 - pos, expected, "{pos}");
    }
    // For a moment that was lost, the video goes on right after it.
    for (clock, pos) in [(lost + 999, lost - 1), (lost + 1_000, lost), (lost + 31_000, lost), (lost + 31_001, lost + 1)] {
        assert_eq!(t.pos(Clock(clock)), Pos(pos), "{clock}");
    }
    // Something else was heard in between, so it happened after that.
    t.hear(&[], steady(38..39, 90_000));
    assert_eq!((start(&t, 38), start(&t, 39)), (1_000, 31_000));
    // With nothing heard before, the times of the site count only if something else is heard there.
    let mut t = video(0);
    t.hear(&[], steady(40..60, 31_000));
    assert_eq!((start(&t, 1), start(&t, 41)), (31_000, 31_000));
    t.hear(&[], steady(20..21, 90_000));
    assert_eq!((start(&t, 1), start(&t, 20), start(&t, 21)), (0, 0, 31_000));
    // And not if chat nearly agrees with them later. Then it is more exact.
    for (later, before) in [(2_000, 2_000), (4_999, 4_999), (-4_999, -4_999), (5_000, 0), (-5_000, 0)] {
        let mut t = video(0);
        t.hear(&[], steady(20..21, 90_000).chain(steady(30..40, later)));
        assert_eq!((start(&t, 1), start(&t, 20), start(&t, 35)), (before, before, later));
    }
}

#[test]
fn strays_and_interruptions_do_not_matter() {
    let with = |strays: &[i64], then: i64| {
        let mut t = video(0);
        // Eight minutes, one message every 20 seconds.
        let said = steady(60..68, 40_000).zip(0..).map(|((p, c), i)| match i {
            _ if strays.contains(&i) => (p, c + 900),
            13.. => (p, c + then),
            _ => (p, c),
        });
        t.hear(&[], said);
        (start(&t, 61), start(&t, 67))
    };
    assert_eq!(with(&[], 0), (40_000, 40_000));
    assert_eq!(with(&[3, 5, 12], 0), (40_000, 40_000));
    assert_eq!(with(&[10, 11, 12], 0), (40_000, 40_000), "the same before and after");
    assert_eq!(with(&[4, 5, 6, 22, 23], 0), (40_000, 40_000), "a minute before counts, too");
    assert_eq!(with(&[3, 4, 5, 6, 22, 23], 0), (0, 0), "but less than that does not");
    assert_eq!(with(&[10, 11, 12], 20_000), (0, 0), "neither side is long enough");
    // Nor do small differences: what most say counts.
    let mut t = video(0);
    t.hear(&[], steady(0..30, 2_000).zip(0..).map(|((p, c), i)| (p, c + [-90, 0, 0, 80, 300][i % 5])));
    assert_eq!((start(&t, 0), start(&t, 15)), (2_000, 2_000));
}

#[test]
fn a_delay_that_ends_was_no_lost_piece() {
    let begin = || {
        let mut t = video(0);
        t.hear(&[], steady(0..10, 1_000).chain(steady(12..22, 30_000)));
        assert_eq!((start(&t, 5), start(&t, 15)), (1_000, 30_000), "it looks like one");
        t
    };
    for (then, minutes, in_between, after) in [
        (1_000, 2, 1_000, 1_000),
        (1_000, 1, 30_000, 30_000), // one minute is not enough to tell
        (25_000, 2, 1_000, 1_000),  // not lost as it seemed, but it is not clear yet how much was
        (25_000, 9, 1_000, 25_000),
        (25_001, 9, 30_000, 25_001), // a small step back
        (31_000, 9, 30_000, 31_000),
    ] {
        let mut t = begin();
        t.hear(&[], steady(24..24 + minutes, then));
        assert_eq!((start(&t, 5), start(&t, 15), start(&t, 24)), (1_000, in_between, after), "{then}, {minutes} minutes");
    }
}

/// On its way up, the delay passes what it will settle on later.
#[test]
fn a_message_far_from_the_next_is_no_evidence() {
    for (before, trouble, start_by_chat) in
        [(60_000, true, 40_000), (61_000, true, 0), (40_000, true, 40_000), (61_000, false, 40_000)]
    {
        let mut t = video(0);
        if trouble {
            t.hear(&[], steady(90..91, 70_000));
        }
        let first = 100 * MIN + 1;
        t.hear(&[], [first - before].into_iter().map(|p| (Pos(p), Clock(p + 40_000))));
        // Less than five minutes by themselves.
        t.hear(&[], steady(100..105, 40_000).take(14));
        assert_eq!(start(&t, 102), start_by_chat, "{before} ms before the others, {trouble}");
    }
}

#[test]
fn asks_about_both_sides_until_it_knows() {
    let mut t = video(0);
    let at = Pos(63 * MIN);
    assert_eq!(t.questions(at), [Pos(55 * MIN), Pos(70 * MIN)]);
    // The page at 63 minutes alone is not enough. Nor does it ask twice.
    t.hear(&[at, Pos(55 * MIN)], steady(62..64, 1_000));
    assert_eq!(t.questions(at), [Pos(70 * MIN)]);
    assert!(!t.knows(at));
    t.hear(&[Pos(70 * MIN)], steady(70..71, 1_000));
    assert_eq!(t.questions(at), []);
    // Between those two places, nothing was lost.
    assert!(t.knows(at) && t.knows(Pos(67 * MIN)) && !t.knows(Pos(61 * MIN)));
    // A little further, it still counts. Much further it does not.
    assert!(t.knows(Pos(74 * MIN)) && !t.knows(Pos(80 * MIN)));
    // As soon as chat says something else, it has to ask again. A single stray is not enough.
    for (messages, knows) in [(1, true), (2, false)] {
        let mut t = t.clone();
        t.hear(&[], steady(71..73, 9_000).take(messages));
        assert_eq!(t.knows(Pos(73 * MIN)), knows, "{messages}");
        assert!(t.knows(Pos(71 * MIN - 1_000)), "before that, nothing changes");
    }
    // Never outside of the video.
    let t = Timeline::new(Clock(0), 8 * MIN, Some(0));
    assert_eq!(t.questions(Pos(0)), [Pos(8 * MIN - 1)]);
    assert_eq!(t.questions(Pos(6 * MIN)), [Pos(0), Pos(8 * MIN - 1)]);
}

#[test]
fn messages_belong_to_their_place_in_the_video() {
    let mut t = video(1_200);
    t.hear(&[], steady(0..30, 2_000));
    let at = Pos(10 * MIN);
    for (written, belongs) in [
        (at.0 + 2_000, at.0 + 2_000),
        (at.0 + 2_090, at.0 + 2_090), // to keep the order
        (at.0 + 1_000, at.0 + 1_000),
        (at.0 + 3_999, at.0 + 3_999),
        (at.0 + 4_000, at.0 + 2_000),
        (at.0 + 999, at.0 + 2_000),
        (at.0 + 90_000, at.0 + 2_000), // the stream was late
    ] {
        assert_eq!(t.belongs(at, Clock(written)), Clock(belongs), "{written}");
    }
    assert_eq!(t.belongs(Pos(0), Clock(-90 * MIN)), Clock(-90 * MIN), "from before the stream");
}

proptest! {
    /// Whatever chat says, time does not run backwards, and every place can be found again.
    #[test]
    fn places_and_moments_agree(
        said in prop::collection::vec((0i64..40, 1i64..12, -60_000i64..60_000), 0..12),
        places in prop::collection::vec(-MIN..700 * MIN, 2..30),
    ) {
        let mut t = video(0);
        let mut minute = 0;
        for (pause, long, start) in said {
            minute += pause;
            t.hear(&[], steady(minute..minute + long, start));
            minute += long;
        }
        let mut places = places;
        places.sort_unstable();
        for w in places.windows(2) {
            let (a, b) = (Pos(w[0]), Pos(w[1]));
            prop_assert!(t.clock(a) <= t.clock(b), "{a:?} comes after {b:?}");
            prop_assert!(t.pos(Clock(a.0)) <= t.pos(Clock(b.0)));
            // A moment that was lost is found a little later, and never earlier.
            let clock = Clock(a.0);
            prop_assert!(t.clock(t.pos(clock)) >= clock);
            // Loading chat depends on this to get on.
            if b > t.pos(clock) {
                prop_assert!(t.clock(b) > clock || t.pos(t.clock(b)) > b);
            }
        }
    }
}
