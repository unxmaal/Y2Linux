//! Who may ask BlueZ for anything: root and the player, not an app (y2r-ga4v).
// SPDX-License-Identifier: GPL-2.0-only
use dbus::blocking::Connection;
use dbus::channel::Channel;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use y2p_core::needs;

const OURS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../buildroot/board/y2/production-overlay/etc/dbus-1/system.d/y2-bluetooth.conf"
);
/// As dbus and BlueZ 5.86 ship theirs, comments left out: `/usr/share/dbus-1/system.conf` and
/// `system.d/bluetooth.conf`. Ours is read after them.
const THEIRS: &str = r#"
  <policy context="default">
    <allow user="*"/>
    <deny own="*"/>
    <deny send_type="method_call"/>
    <allow send_type="signal"/>
    <allow send_requested_reply="true" send_type="method_return"/>
    <allow send_requested_reply="true" send_type="error"/>
    <allow receive_type="method_call"/>
    <allow receive_type="method_return"/>
    <allow receive_type="error"/>
    <allow receive_type="signal"/>
    <allow send_destination="org.freedesktop.DBus" send_interface="org.freedesktop.DBus"/>
  </policy>
  <policy user="root">
    <allow own="org.bluez"/>
    <allow send_destination="org.bluez"/>
    <allow send_interface="org.freedesktop.DBus.ObjectManager"/>
  </policy>
  <policy context="default">
    <allow send_destination="org.bluez"/>
  </policy>
"#;

/// The bus lets in only users it finds in /etc/passwd, where a test host has no player (991): one
/// that every host has takes its place in the rule.
const STANDS_IN: u32 = 1;
const PLAYER: &str = "<policy user=\"991\">";

struct Bus(Child);
impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What a user's call to `to` comes to: `true` if it was let through (here nobody answers it).
fn reaches(address: &str, user: u32, to: &str, method: &str) -> bool {
    let out = Command::new("dbus-send")
        .args([
            &format!("--bus={address}"),
            "--print-reply",
            "--reply-timeout=300",
        ])
        .args([&format!("--dest={to}"), "/org/bluez/hci0", method])
        .uid(user)
        .gid(user)
        .output()
        .expect("dbus-send");
    let said = String::from_utf8_lossy(&out.stderr);
    let refused = said.contains("org.freedesktop.DBus.Error.AccessDenied");
    assert!(
        refused || said.contains("org.freedesktop.DBus.Error.NoReply"),
        "{user}: {said}"
    );
    !refused
}

#[test]
fn only_root_and_the_player_reach_bluez() {
    let has = |program| Command::new(program).arg("--version").output().is_ok();
    if !needs::root() || !needs::host(has("dbus-daemon") && has("dbus-send"), "dbus-daemon") {
        return;
    }
    let dir = std::env::temp_dir().join(format!("y2-bluez-policy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o755)).unwrap();
    let ours = std::fs::read_to_string(OURS).unwrap();
    assert_eq!(ours.matches(PLAYER).count(), 1, "one rule for the player");
    let rule = format!("<policy user=\"{STANDS_IN}\">");
    std::fs::write(dir.join("ours.conf"), ours.replace(PLAYER, &rule)).unwrap();
    let config = dir.join("bus.conf");
    let socket = dir.join("bus");
    std::fs::write(
        &config,
        format!(
            "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \
             \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig>\
             <listen>unix:path={}</listen><auth>EXTERNAL</auth>{THEIRS}\
             <include>ours.conf</include></busconfig>\n",
            socket.display()
        ),
    )
    .unwrap();
    let mut daemon = Command::new("dbus-daemon")
        .arg(format!("--config-file={}", config.display()))
        .args(["--nofork", "--nopidfile", "--print-address=1"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let out = daemon.stdout.take().unwrap();
    let _bus = Bus(daemon);
    let mut address = String::new();
    BufReader::new(out).read_line(&mut address).unwrap();
    let address = address.trim();
    assert!(!address.is_empty(), "the bus does not start");

    let mut channel = Channel::open_private(address).unwrap();
    channel.register().unwrap();
    let bluez = Connection::from(channel);
    bluez.request_name("org.bluez", false, false, true).unwrap();
    let unique = bluez.unique_name().to_string();
    // Reads what arrives and answers nothing, until the test ends.
    std::thread::spawn(move || {
        while bluez
            .channel()
            .blocking_pop_message(Duration::from_secs(60))
            .is_ok()
        {}
    });
    let all = [
        "org.bluez.Adapter1.StartDiscovery",
        "org.freedesktop.DBus.ObjectManager.GetManagedObjects",
        "org.freedesktop.DBus.Properties.Get",
    ];
    let mut wrong = Vec::new();
    for (user, may) in [(0, true), (STANDS_IN, true), (2, false), (65534, false)] {
        for method in all {
            for to in ["org.bluez", &unique] {
                if reaches(address, user, to, method) != may {
                    wrong.push((user, method, to.to_owned()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "not as wanted: {wrong:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
