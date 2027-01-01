//! The end of a search: BlueZ refuses a stop that comes after the search is over, forgets who
//! searched, and shows `Discovering` from then on. The next search then starts nothing.
use super::hostile::{stranger, turn};
use super::*;

const ON: Request = Request::Strengths { on: true };
const OFF: Request = Request::Strengths { on: false };
const SCAN: Request = Request::Scan { on: true };
const SCANNED: Request = Request::Scan { on: false };
const SOON: Duration = Duration::from_secs(4);

fn begins(h: &Harness, request: Request) {
    h.done(request);
    fake_until(h, SOON, |f| f.on_air).expect("nothing searches in the radio");
}

fn ends(h: &Harness, request: Request) -> Fake {
    h.done(request);
    fake_until(h, SOON, |f| !f.ours && f.discovering == f.others).expect("still discovering")
}

#[test]
fn an_apps_search_ends_with_its_filter() {
    let _turn = turn();
    let Some(h) = stranger("endfilter", Fake::default()) else {
        return;
    };
    begins(&h, ON);
    // Taken back first, the filter would start the search again, and the stop come too late.
    assert_eq!(ends(&h, OFF).searches, ["every", "start", "stop"]);
    begins(&h, SCAN);
    let fake = ends(&h, SCANNED);
    assert_eq!(fake.searches[3..], ["plain", "start", "stop"]);
    pass(Duration::from_secs(30));
    assert_eq!(h.fake().searches.len(), 6, "asked again");
}

#[test]
fn a_stop_that_came_too_late_leaves_nothing_standing() {
    let _turn = turn();
    let Some(h) = stranger("endlate", Fake::default()) else {
        return;
    };
    for (on, off) in [(ON, OFF), (ON, OFF), (SCAN, SCANNED), (SCAN, SCANNED)] {
        h.change(|f| f.searches.clear());
        begins(&h, on.clone());
        h.change(|f| f.over = true);
        let fake = ends(&h, off.clone());
        assert!(!fake.on_air);
        let tail = &fake.searches[fake.searches.len() - 3..];
        assert_eq!(tail, ["stop", "start", "stop"]);
        // The next search is a real one, and the quiet after it is one too.
        begins(&h, on.clone());
        let asked = ends(&h, off).searches.len();
        pass(Duration::from_secs(30));
        assert_eq!(h.fake().searches.len(), asked, "asked again");
    }
}

#[test]
fn a_search_asked_for_while_the_late_stop_is_made_good_really_starts() {
    let _turn = turn();
    let Some(h) = stranger("endnext", Fake::default()) else {
        return;
    };
    begins(&h, SCAN);
    h.change(|f| f.over = true);
    h.done(SCANNED);
    h.done(SCAN);
    fake_until(&h, SOON, |f| f.on_air && f.searches.len() > 4).expect("a silent search");
    pass(Duration::from_secs(2));
    assert!(h.fake().on_air, "ended with the one before");
}

#[test]
fn another_programs_search_goes_on_and_is_not_asked_about() {
    let _turn = turn();
    for over in [false, true] {
        let fake = Fake {
            others: true,
            ..Fake::default()
        };
        let Some(h) = stranger(&format!("endothers{over}"), fake) else {
            return;
        };
        begins(&h, ON);
        h.change(|f| f.over = over);
        ends(&h, OFF);
        // A stop that came too late is made good with a search of its own, and that is all.
        let asked = if over { 5 } else { 3 };
        fake_until(&h, SOON, |f| !f.ours && f.searches.len() == asked).expect("not made good");
        pass(Duration::from_secs(30));
        let fake = h.fake();
        assert!(fake.discovering && fake.on_air, "it was not ours to end");
        assert_eq!(fake.searches.len(), asked, "{:?}", fake.searches);
    }
}

#[test]
fn a_stop_that_got_no_answer_is_asked_for_again() {
    let _turn = turn();
    let fake = Fake {
        lost_stops: 2,
        ..Fake::default()
    };
    let Some(h) = stranger("endlost", fake) else {
        return;
    };
    begins(&h, ON);
    h.done(OFF);
    let fake = fake_until(&h, Duration::from_secs(60), |f| !f.on_air);
    let fake = fake.expect("the radio searches for nobody");
    assert_eq!(fake.searches, ["every", "start", "lost", "lost", "stop"]);
}

/// BlueZ says that no search is ours, again and again: that is the end of it.
#[test]
fn a_flag_that_stands_for_good_is_left_alone() {
    let _turn = turn();
    let Some(h) = stranger("endstands", Fake::default()) else {
        return;
    };
    begins(&h, ON);
    h.change(|f| (f.over, f.stands) = (true, true));
    h.done(OFF);
    pass(Duration::from_secs(20));
    let asked = h.fake().searches.len();
    pass(Duration::from_secs(60));
    assert_eq!(h.fake().searches.len(), asked, "for ever");
}

#[test]
fn bluez_may_end_while_the_late_stop_is_made_good() {
    let _turn = turn();
    let Some(mut h) = stranger("endrestart", Fake::default()) else {
        return;
    };
    begins(&h, ON);
    h.change(|f| (f.over, f.discovery_takes) = (true, Duration::from_secs(40)));
    h.done(OFF);
    pass(Duration::from_secs(1));
    h.change(|f| {
        (f.ours, f.over, f.discovering, f.on_air) = (false, false, false, false);
        f.discovery_takes = Duration::ZERO;
        f.filter = "";
    });
    h.restart_bluez();
    pass(Duration::from_secs(3));
    h.done(SCAN);
    fake_until(&h, LONG, |f| f.on_air).expect("no search after the restart");
    pass(Duration::from_secs(5));
    assert!(h.fake().on_air, "ended with the one before");
}
