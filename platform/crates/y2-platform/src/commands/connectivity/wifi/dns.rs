//! The DNS probe of a usable lease and its schedule.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::observe_wifi::wifi;
use super::wpa::digits;
use crate::commands::network::publish;
use crate::commands::observation::snapshot::Wifi;
use crate::reply::Failure;
use serde::Serialize;
use serde_json::Value;
use std::{ffi::CString, net::Ipv4Addr, sync::mpsc, time::Duration};
use y2p_core::{command, json::Object, Root};

/// How long a DNS probe waits for its answer.
const LOOKUP_S: f64 = 3.0;

/// Asked when the probe host has only a local address: a home router may answer for the clock's name,
/// a captive portal answers so for every name.
const SECOND_HOST: &str = "example.com";

/// The libc resolver in process on a bounded worker (plan §5a), answered as a command is: ok with
/// the number of public addresses, `command_failed` on a resolver error, `command_timeout` after
/// `LOOKUP_S` (the lookup is left to end on its own: resolv.conf bounds it to 2 s per server).
fn lookup(hostname: &str) -> command::Outcome {
    let host = hostname.to_owned();
    let (sender, receiver) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("dns-probe".into())
        .spawn(move || {
            let _ = sender.send(match public(&host) {
                Some(0) => public(SECOND_HOST),
                found => found,
            });
        });
    let failed = |reason: &str| command::Outcome {
        ok: false,
        reason: Some(reason.into()),
        output: None,
    };
    if started.is_err() {
        return failed("command_unavailable");
    }
    match receiver.recv_timeout(Duration::from_secs_f64(LOOKUP_S)) {
        Ok(Some(count)) => command::Outcome {
            ok: true,
            reason: None,
            output: Some(count.to_string()),
        },
        Ok(None) => failed("command_failed"),
        Err(_) => failed("command_timeout"),
    }
}

/// How many addresses outside the local network `host` has; None when it has no answer at all.
fn public(host: &str) -> Option<usize> {
    let found = getaddrinfo(host)?;
    Some(found.iter().filter(|address| !local(**address)).count())
}

/// Whether an address cannot be a host of the internet: a captive portal gives such a one.
fn local(address: Ipv4Addr) -> bool {
    let shared = address.octets()[0] == 100 && address.octets()[1] & 0xc0 == 64;
    address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_unspecified()
        || shared
}

/// The IPv4 addresses of `socket.getaddrinfo(host, None, socket.AF_INET)`.
fn getaddrinfo(host: &str) -> Option<Vec<Ipv4Addr>> {
    let name = CString::new(host).ok()?;
    // SAFETY: zeroed hints are valid (all fields 0/null); AF_INET results carry a sockaddr_in; the
    // result list is freed below.
    unsafe {
        let mut hints: libc::addrinfo = std::mem::zeroed();
        hints.ai_family = libc::AF_INET;
        let mut list: *mut libc::addrinfo = std::ptr::null_mut();
        if libc::getaddrinfo(name.as_ptr(), std::ptr::null(), &hints, &mut list) != 0 {
            return None;
        }
        let mut found = Vec::new();
        let mut next = list;
        while !next.is_null() {
            if !(*next).ai_addr.is_null() {
                let address = (*next).ai_addr.cast::<libc::sockaddr_in>();
                let raw = std::ptr::read_unaligned(address).sin_addr.s_addr;
                found.push(Ipv4Addr::from(raw.to_ne_bytes()));
            }
            next = (*next).ai_next;
        }
        libc::freeaddrinfo(list);
        Some(found)
    }
}

/// Resolve the probe host on the lease `observed` saw: the published `dns.json`, or None when the
/// lease changed meanwhile (its answer would prove nothing about the new one).
pub fn probe_dns(root: &Root, observed: &Wifi) -> Result<Option<Object>, Failure> {
    if observed.ip_addresses.is_empty() || observed.default_route.is_empty() {
        return Ok(None);
    }
    let config = root.json_object("/etc/y2linux/network-policy.json");
    let host = |h: &str| {
        (1..=253).contains(&h.len())
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    };
    let hostname = match config.get("dns_probe_host") {
        None => "pool.ntp.org".to_owned(),
        Some(Value::String(h)) if host(h) => h.clone(),
        Some(_) => return Err(Failure::value("invalid_dns_probe_host")),
    };
    let epoch = root.read("/run/y2/wifi-epoch");
    // Standard libc resolver, bounded; no custom DNS protocol. Below a fixture root the lookup is a
    // request the test answers (`getaddrinfo <host>`: the number of addresses).
    let answer = if root.is_real() {
        lookup(&hostname)
    } else {
        command::run(root, &["getaddrinfo", &hostname], LOOKUP_S)
    };
    let after = wifi(root, Some(observed));
    if root.read("/run/y2/wifi-epoch") != epoch
        || after.association_id != observed.association_id
        || after.ip_addresses != observed.ip_addresses
        || after.default_route != observed.default_route
    {
        return Ok(None);
    }
    let output = answer.output.unwrap_or_default();
    let ok = answer.ok && digits(&output) && !output.trim_start_matches('0').is_empty();
    let value = Dns {
        epoch,
        ok,
        address: observed.ip_addresses.first().cloned(),
        bssid: observed.association_id.clone(),
        probe_host: hostname,
        reason: (!ok).then_some("dns_unavailable"),
    };
    publish(root, "dns", &value).map(Some)
}

/// `/run/y2/dns.json` before `publish` adds its identity: whether this lease's resolver answered.
#[derive(Serialize)]
struct Dns {
    epoch: Option<String>,
    ok: bool,
    /// The lease's first address and the access point it was probed through.
    address: Option<String>,
    bssid: Option<String>,
    probe_host: String,
    reason: Option<&'static str>,
}

/// Probe newly usable leases immediately; bound retries on the same lease.
///
/// A confirmed lease is re-checked every five minutes, not every 30 s: each probe is a radio exchange
/// (and cost ≈260 ms CPU while it was a Python resolver). snapshot::wifi::DNS_FRESH_S keeps Online
/// across one late re-check.
#[derive(Default)]
pub struct DnsProbeSchedule {
    key: Option<(String, Option<String>, Vec<String>)>,
    deadline: f64,
}

impl DnsProbeSchedule {
    pub const RETRY_S: f64 = 30.0;
    pub const CONFIRMED_S: f64 = 300.0;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn confirmed(&mut self, now: f64) {
        self.deadline = now + Self::CONFIRMED_S;
    }

    pub fn due(&mut self, observed: &Wifi, epoch: Option<&str>, now: f64) -> bool {
        let epoch = epoch.unwrap_or_default();
        if observed.association.as_deref() != Some("COMPLETED")
            || epoch.is_empty()
            || observed.ip_addresses.is_empty()
            || observed.default_route.is_empty()
        {
            return false;
        }
        let key = (
            epoch.to_owned(),
            observed.association_id.clone(),
            observed.ip_addresses.clone(),
        );
        let same = self.key.as_ref() == Some(&key);
        if !same {
            self.key = Some(key);
            self.deadline = 0.0;
        }
        if now < self.deadline {
            return false;
        }
        self.deadline = now + Self::RETRY_S;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_answered_with_a_local_address_is_no_internet() {
        // What a captive portal gives for every name.
        assert_eq!(public("localhost"), Some(0));
        for (text, expected) in [
            ("192.168.4.1", true),
            ("10.0.0.1", true),
            ("172.16.0.1", true),
            ("100.64.0.1", true),
            ("169.254.1.1", true),
            ("0.0.0.0", true),
            ("100.128.0.1", false),
            ("172.32.0.1", false),
            ("162.159.200.1", false),
        ] {
            assert_eq!(local(text.parse().unwrap()), expected, "{text}");
        }
    }
}
