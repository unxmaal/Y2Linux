//! `y2-platform tailnet`: on, off, the login and what it is doing. Names, addresses and login
//! addresses are for who asked: they go into no file, log or report.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::cli::Given;
use crate::commands::Command;
use crate::reply::{atomic_json, unlink_missing_ok};
use std::{
    thread,
    time::{Duration, Instant},
};
use y2p_core::{command, json};

const SERVICE: &str = "/etc/init.d/S51y2-tailnet";

/// What `tailscale status --json` says of this player.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Told {
    backend_state: String,
    #[serde(rename = "AuthURL")]
    auth_url: String,
    #[serde(rename = "Self")]
    own: Option<Own>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Own {
    #[serde(rename = "DNSName")]
    name: String,
    /// `null` before the login.
    #[serde(rename = "TailscaleIPs")]
    addresses: Option<Vec<String>>,
}

#[derive(Serialize, Default)]
struct Status {
    schema: &'static str,
    state: &'static str,
    /// Seconds until it switches itself off.
    ends_in: Option<i64>,
    name: Option<String>,
    address: Option<String>,
    login_url: Option<String>,
    /// Whether the owner can log in over it: a public key is on the player.
    ssh: bool,
}

fn client(root: &Root, args: &[&str], timeout: f64) -> command::Outcome {
    command::run(root, &[&CLIENT, args].concat(), timeout)
}

fn running(root: &Root) -> bool {
    let path = root.path(LOCK);
    path.exists() && matches!(y2p_core::lock::try_exclusive(&path), Ok(None))
}

fn status(root: &Root) -> Status {
    let mut status = Status {
        schema: "org.y2linux.tailnet/v1",
        ssh: owner_key(root),
        ..Status::default()
    };
    let choice = choice(root);
    if let Choice::For(left) = choice {
        status.ends_in = Some(left.ceil() as i64);
    }
    status.state = if !installed(root) {
        "Unavailable"
    } else if choice == Choice::Off {
        "Off"
    } else if !wifi_up(root) {
        "WaitingForWifi"
    } else {
        ask(root, &mut status)
    };
    status
}

fn ask(root: &Root, status: &mut Status) -> &'static str {
    let answer = client(root, &["status", "--json", "--peers=false"], 5.0);
    // No answer: it is not up yet.
    let Some(text) = answer.output.filter(|_| answer.ok) else {
        return "Starting";
    };
    let Ok(told) = serde_json::from_str::<Told>(&text) else {
        return "Unknown";
    };
    match told.backend_state.as_str() {
        "Running" => {
            let own = told.own.unwrap_or_default();
            status.name = Some(own.name.trim_end_matches('.').to_owned());
            status.address = own.addresses.into_iter().flatten().next();
            "Online"
        }
        "NeedsLogin" => {
            status.login_url = Some(told.auth_url).filter(|url| !url.is_empty());
            "NeedsLogin"
        }
        "NeedsMachineAuth" => "NeedsApproval",
        _ => "Starting",
    }
}

fn signal(root: &Root, signal: libc::c_int) {
    let pid = root.integer("/run/y2/tailnet.pid").filter(|pid| *pid > 1);
    let Some(pid) = pid.filter(|_| root.is_real() && running(root)) else {
        return;
    };
    let line = root.read(&format!("/proc/{pid}/cmdline"));
    if line.is_some_and(|line| line.contains("tailnet-daemon")) {
        let _ = libc::pid_t::try_from(pid).map(|pid| y2p_core::sys::kill(pid, signal));
    }
}

fn on(root: &Root, minutes: Option<i64>) -> Outcome {
    if !installed(root) {
        return Err(Failure::value("tailnet_not_installed"));
    }
    if minutes.is_some_and(|minutes| !(1..=7 * 24 * 60).contains(&minutes)) {
        return Err(Failure::value("minutes_out_of_range"));
    }
    if let Some(minutes) = minutes {
        let until = now(root) + minutes as f64 * 60.0;
        atomic_json(&root.path(TIMED), &Timed { until }, false)?;
        unlink_missing_ok(&root.path(ALWAYS))?;
    } else {
        atomic_json(&root.path(ALWAYS), &json::Object::new(), true)?;
        unlink_missing_ok(&root.path(TIMED))?;
    }
    if running(root) {
        // A signal without a meaning of its own: the daemon looks again.
        signal(root, libc::SIGCHLD);
    } else if !command::run(root, &[SERVICE, "start"], 5.0).ok {
        return Err(Failure::value("tailnet_not_started"));
    }
    Reply::unsorted(&status(root), 0)
}

fn off(root: &Root) -> Result<(), Failure> {
    unlink_missing_ok(&root.path(ALWAYS))?;
    unlink_missing_ok(&root.path(TIMED))?;
    signal(root, libc::SIGTERM);
    let until = Instant::now() + Duration::from_secs(10);
    while running(root) {
        if Instant::now() > until {
            return Err(Failure::value("tailnet_still_running"));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

/// Asks for the address where the owner lets the player in; `server` for one of the owner's own.
fn login(root: &Root, server: Option<&str>) -> Outcome {
    if server.is_some_and(|url| !url.starts_with("https://") && !url.starts_with("http://")) {
        return Err(Failure::value("server_not_an_address"));
    }
    let before = status(root);
    if !matches!(before.state, "NeedsLogin" | "Online" | "NeedsApproval") {
        return Err(Failure::value("tailnet_not_running"));
    }
    if before.state == "NeedsLogin" {
        let server = server.map(|url| format!("--login-server={url}"));
        let up = "up --reset --accept-dns=false --hostname=y2 --timeout=8s";
        let mut args: Vec<_> = up.split(' ').collect();
        args.extend(server.as_deref());
        // It ends unfinished: the owner takes longer. tailscaled keeps waiting for them.
        client(root, &args, 12.0);
    }
    let after = status(root);
    if after.state == "NeedsLogin" && after.login_url.is_none() {
        return Err(Failure::value("no_login_address"));
    }
    Reply::unsorted(&after, 0)
}

/// Off, and nothing of the login left. The network forgets the player only if it can be told.
fn logout(root: &Root) -> Outcome {
    let told = status(root).state == "Online" && client(root, &["logout"], 10.0).ok;
    off(root)?;
    let state = root.path(HOME);
    if state.exists() {
        fs::remove_dir_all(&state).at(&state)?;
    }
    let answer = serde_json::json!({"state": "SignedOut", "network_told": told});
    Reply::unsorted(&answer, 0)
}

pub fn route(given: &Given) -> Option<Command> {
    let minutes = match given.value("--minutes") {
        Some(text) => Some(y2p_core::root::parse_int(text)?),
        None => None,
    };
    let server = given.value("--server").map(str::to_owned);
    Some(match given.positional.as_deref()? {
        "status" => Box::new(|root| Reply::unsorted(&status(root), 0)),
        "on" => Box::new(move |root| on(root, minutes)),
        "off" => Box::new(|root| {
            off(root)?;
            Reply::unsorted(&status(root), 0)
        }),
        "login" => Box::new(move |root| login(root, server.as_deref())),
        "logout" => Box::new(logout),
        _ => return None,
    })
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;
