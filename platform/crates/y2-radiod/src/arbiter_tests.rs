//! What the arbiter tells the Bluetooth controller about its clients.
use super::*;
use crate::bt::{Handle, Order};
use std::os::unix::net::UnixStream;

fn client() -> (Client, UnixStream) {
    let (ours, theirs) = UnixStream::pair().expect("pair");
    (Client::for_tests(ours), theirs)
}

#[test]
fn only_a_subscribers_end_is_told_and_the_last_one_named() {
    let dir = std::env::temp_dir().join(format!("y2-radiod-arbiter-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("run/y2")).expect("fixture");
    let root = Root::new(&dir);
    let (bt, told) = Handle::for_tests().expect("handle");
    let mut arbiter = Arbiter {
        root: root.clone(),
        journal: Journal::new(&root),
        bt,
        desired_wifi: false,
        bluetooth: Bluetooth::default(),
        wifi: WifiPower::default(),
        hold: None,
        asleep_with: None,
        subscribers: Vec::new(),
        sequence: 0,
        streaming: false,
        rate: rate::Watch::default(),
    };
    let ((asking, _a), (first, _b), (second, _c)) = (client(), client(), client());
    let ids = (asking.id, first.id, second.id);
    arbiter.event(Event::Request(Request::State, asking));
    arbiter.event(Event::Request(Request::Subscribe, first));
    arbiter.event(Event::Request(Request::Subscribe, second));
    for id in [ids.0, ids.1, ids.2, ids.2] {
        arbiter.event(Event::Gone(id));
    }
    let gone: Vec<(u64, bool)> = told
        .try_iter()
        .filter_map(|order| match order {
            Order::Gone { client, last } => Some((client, last)),
            Order::Request(..) => None,
        })
        .collect();
    assert_eq!(gone, [(ids.1, false), (ids.2, true)]);
    std::fs::remove_dir_all(dir).expect("cleanup");
}
