//! Where a package comes from: the owner's local directory or the release channel over HTTPS
//! (`Io`, the channel, the streams and their copy with its live progress).
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    atomic_json, clock, download, free, journal_state, json, private_directory, py, record,
    stage_lock, status, Duration, File, Net, OpenOptions, Ordering, Path, PathBuf, Raise, Read,
    Response, Result, Root, Sha256, Value, VecDeque, CANCELLED, CHANNEL, CLOCK_WAIT_S,
    NETWORK_WAIT_S, PROGRESS, RETRY_PAUSE,
};
use crate::commands::connectivity::published;
use serde::Deserialize;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use y2p_contract::update::{DownloadPhase, DownloadProgress, Source as Shown};
use y2p_core::lenient;

/// The release channel: the shipped one, with the owner's `name` and `manifest_url` from
/// /data/updates/channel.json where it names them. Redirects go only to the shipped hosts.
pub(super) struct Channel {
    /// Shown as `update status`'s `channel` (none without one).
    pub(super) name: Option<String>,
    pub(super) manifest_url: ManifestUrl,
    pub(super) allowed_redirect_hosts: Vec<String>,
    /// The only key whose signature counts there; none for an owner's own manifest.
    pub(super) key_id: Option<String>,
    /// It has had an index from its first release on: without one it is not read.
    pub(super) needs_index: bool,
    /// The shipped channel's signed release index, unless the owner names a manifest of their own.
    pub(super) index: Option<ReleaseIndex>,
}

/// Where the channel's signed release index lies (`releases.json`, `releases.sig`) and where one
/// release's files lie by its tag (`{tag}` in `release_url`, which ends in `manifest.json`).
pub(super) struct ReleaseIndex {
    pub(super) index_url: String,
    pub(super) release_url: String,
}

impl ReleaseIndex {
    /// The folder the index's files are fetched from.
    pub(super) fn base(&self) -> std::result::Result<String, String> {
        match self.index_url.strip_suffix("releases.json") {
            Some(_) => download::base_url(&format!(
                "{}manifest.json",
                &self.index_url[..self.index_url.len() - "releases.json".len()]
            )),
            None => Err("HTTPS_release_index_URL_required".into()),
        }
    }

    /// The folder of the release with this tag (a tag the core checked: letters, digits, `._-`).
    pub(super) fn release(&self, tag: &str) -> std::result::Result<String, String> {
        if !self.release_url.contains("{tag}") {
            return Err("release_URL_without_tag".into());
        }
        download::base_url(&self.release_url.replace("{tag}", tag))
    }
}

/// The channel's `manifest_url` as written.
pub(super) enum ManifestUrl {
    Missing,
    Text(String),
    /// Anything else (a number, say), and whether Python called it true.
    Other(bool),
}

/// update-channel.json (shipped) or /data/updates/channel.json (the owner's).
#[derive(Deserialize, Default)]
#[serde(default)]
struct ChannelFile {
    #[serde(deserialize_with = "lenient::present")]
    name: Option<Value>,
    #[serde(deserialize_with = "lenient::present")]
    manifest_url: Option<Value>,
    /// Only a list of names: anything else (an empty or non-string entry too) allows no redirect.
    #[serde(deserialize_with = "lenient::texts")]
    allowed_redirect_hosts: Option<Vec<String>>,
    #[serde(deserialize_with = "lenient::present")]
    index_url: Option<Value>,
    #[serde(deserialize_with = "lenient::present")]
    release_url: Option<Value>,
    #[serde(deserialize_with = "lenient::text")]
    key_id: Option<String>,
    #[serde(skip)]
    needs_index: bool,
    /// Several places instead of the one above, the preferred one first.
    #[serde(deserialize_with = "lenient::or_default")]
    sources: Vec<Place>,
}

/// One entry of the shipped channel's `sources`.
#[derive(Deserialize, Clone)]
struct Place {
    id: String,
    title: String,
    /// Without one the list does not read, and there is no channel.
    key_id: String,
    manifest_url: String,
    index_url: Option<String>,
    release_url: Option<String>,
    #[serde(default)]
    one_way: bool,
    #[serde(default)]
    needs_index: bool,
}

/// The owner's choice among the shipped sources.
const CHOICE: &str = "/data/updates/source.json";

#[derive(Deserialize, Default)]
#[serde(default)]
struct Choice {
    #[serde(deserialize_with = "lenient::text")]
    id: Option<String>,
}

/// The shipped sources and the chosen one's place: the first without a choice, or with one this
/// image does not name.
fn places(root: &Root) -> (Vec<Place>, usize) {
    let shipped: ChannelFile = lenient::read(root.json_object(CHANNEL));
    let choice: Choice = lenient::read(root.json_object(CHOICE));
    let chosen = shipped
        .sources
        .iter()
        .position(|place| Some(&place.id) == choice.id.as_ref());
    (shipped.sources, chosen.unwrap_or(0))
}

/// The sources as `update status` shows them.
pub(super) fn sources(root: &Root) -> Vec<Shown> {
    let (places, chosen) = places(root);
    let shown = places.into_iter().enumerate().map(|(at, place)| Shown {
        id: place.id,
        title: place.title,
        chosen: at == chosen,
        one_way: place.one_way,
    });
    shown.collect()
}

/// `update source --source ID`: checks and downloads use this source from now on. What the other one
/// offered or left half downloaded is forgotten; a downloaded update waiting for its installation is
/// not (cancel it first).
pub(super) fn choose(root: &Root, id: Option<&str>) -> Result<Value> {
    let known = |place: &Place| Some(place.id.as_str()) == id;
    if !places(root).0.iter().any(known) {
        return Err(Raise::value("update_source_unknown"));
    }
    let directory = root.path("/data/updates");
    private_directory(&directory)?;
    let _lock = stage_lock(&directory)?;
    if !journal_state(root).terminal() {
        return Err(Raise::value("update_pending"));
    }
    let (places, chosen) = places(root);
    if !known(&places[chosen]) {
        for name in ["download.json", "last-check.json"] {
            let _ = crate::reply::unlink_missing_ok(&directory.join(name));
        }
    }
    atomic_json(&root.path(CHOICE), &json!({"schema": 1, "id": id}), true)?;
    Ok(json!(status(root)))
}

pub(super) fn channel(root: &Root) -> Channel {
    let mut shipped: ChannelFile = lenient::read(root.json_object(CHANNEL));
    let (mut places, chosen) = places(root);
    if !places.is_empty() {
        let place = places.swap_remove(chosen);
        shipped.name = Some(place.id.into());
        shipped.manifest_url = Some(place.manifest_url.into());
        shipped.key_id = Some(place.key_id);
        shipped.needs_index = place.needs_index;
        shipped.index_url = place.index_url.map(Value::from);
        shipped.release_url = place.release_url.map(Value::from);
    }
    let owner: ChannelFile = lenient::read(root.json_object("/data/updates/channel.json"));
    // An owner's own manifest is read as before: the index names only the shipped channel's releases.
    let index = match (
        &owner.manifest_url,
        &shipped.index_url,
        &shipped.release_url,
    ) {
        (None, Some(Value::String(index_url)), Some(Value::String(release_url))) => {
            Some(ReleaseIndex {
                index_url: index_url.clone(),
                release_url: release_url.clone(),
            })
        }
        _ => None,
    };
    let key_id = shipped.key_id.filter(|_| owner.manifest_url.is_none());
    let needs_index = shipped.needs_index && owner.manifest_url.is_none();
    let manifest_url = match owner.manifest_url.or(shipped.manifest_url) {
        None => ManifestUrl::Missing,
        Some(Value::String(url)) => ManifestUrl::Text(url),
        Some(other) => ManifestUrl::Other(py::truthy(&other)),
    };
    Channel {
        name: match owner.name.or(shipped.name) {
            Some(Value::String(name)) => Some(name),
            _ => None,
        },
        manifest_url,
        key_id,
        needs_index,
        allowed_redirect_hosts: shipped
            .allowed_redirect_hosts
            .filter(|hosts| hosts.iter().all(|h| !h.is_empty()))
            .unwrap_or_default(),
        index,
    }
}

impl ManifestUrl {
    /// `not channel(ctx).get('manifest_url')`: truthiness only.
    pub(super) fn set(&self) -> bool {
        match self {
            ManifestUrl::Missing => false,
            ManifestUrl::Text(url) => !url.is_empty(),
            ManifestUrl::Other(truthy) => *truthy,
        }
    }
}

/// What `fstatvfs` says about the volume an update writes to.
pub(super) struct Space {
    pub(super) readonly: bool,
    pub(super) available: i128,
    pub(super) files: u64,
    pub(super) favail: u64,
}

/// What a check or download needs beyond the root's files and commands: the clock's TLS readiness,
/// the wall clock, the release server, the free space on Y2DATA, the staging directory's name and
/// the waits for Wi-Fi. [`Player`] is the player's own; unit tests give theirs (update_tests.rs).
pub(super) trait Io {
    /// `y2-platform time`'s record (`tls_ready`, `entropy_ready`).
    fn time_status(&self, root: &Root) -> crate::commands::time::Status {
        crate::commands::service::time_status(root)
    }

    /// Seconds since the epoch: when the daily check last ran and runs now.
    fn now(&self) -> f64 {
        crate::commands::time::wall()
    }

    /// One file of the release over HTTPS (`url`: the channel's base and the file's name), following
    /// redirects only to `hosts`.
    fn fetch(&self, url: &str, hosts: &[String], cancellable: bool) -> Result<Stream> {
        let response = download::open(url, hosts, cancellable).map_err(Raise::Net)?;
        if response.status != 200 {
            return Err(Raise::value("HTTP_status"));
        }
        Ok(Stream::Http(response))
    }

    /// The free space and inodes of the volume `file` is on.
    fn space(&self, file: &File) -> Result<Space> {
        let info = y2p_core::sys::fstatvfs(file.as_fd())?;
        Ok(Space {
            readonly: info.read_only(),
            available: info.bavail as i128 * info.frsize as i128,
            files: info.files,
            favail: info.favail,
        })
    }

    /// The staging directory's name, `.incoming-<uuid4 hex>`; below a fixture root a host test may
    /// fix it (`Y2_FIXTURE_TOKEN`, tests/platform_cases/service.py).
    fn token(&self, root: &Root) -> Result<String> {
        if !root.is_real() {
            if let Ok(fixed) = std::env::var("Y2_FIXTURE_TOKEN") {
                return Ok(format!(".incoming-{fixed}"));
            }
        }
        let id = py::uuid4()?;
        Ok(format!(".incoming-{}", id.replace('-', "")))
    }

    /// How long a check waits for Wi-Fi to be online.
    fn network_wait(&self) -> f64 {
        NETWORK_WAIT_S
    }

    /// How long a check on an Online network waits for the clock's first NTP answer.
    fn clock_wait(&self) -> f64 {
        CLOCK_WAIT_S
    }

    /// The pause before another manifest attempt.
    fn retry_pause(&self) -> Duration {
        RETRY_PAUSE
    }
}

/// The player's clocks, network and volume.
pub(super) struct Player;

impl Io for Player {}

/// Live download progress for Reborn in RAM (OTA-48): bytes, speed over the last few seconds and time
/// left, at most four times a second. The durable journal on Y2DATA only records the start and the
/// result.
pub(super) struct Progress {
    pub(super) root: Root,
    pub(super) path: PathBuf,
    pub(super) release: Value,
    pub(super) total: i64,
    pub(super) samples: VecDeque<(f64, i64)>,
    pub(super) written: f64,
    pub(super) done: i64,
}

impl Progress {
    const WINDOW: f64 = 4.0;

    pub(super) fn new(root: &Root, release: Value, total: i64) -> Self {
        Self {
            root: root.clone(),
            path: root.path(PROGRESS),
            release,
            total,
            samples: VecDeque::new(),
            written: 0.0,
            done: 0,
        }
    }

    pub(super) fn publish(&mut self, phase: DownloadPhase, force: bool) {
        let now = self.root.clock().monotonic();
        if !force && now - self.written < 0.25 {
            return;
        }
        self.written = now;
        self.samples.push_back((now, self.done));
        while self.samples.len() > 2 && now - self.samples[0].0 > Self::WINDOW {
            self.samples.pop_front();
        }
        let ((t0, b0), (t1, b1)) = (self.samples[0], self.samples[self.samples.len() - 1]);
        let speed = (t1 - t0 >= 0.5).then(|| ((b1 - b0) as f64 / (t1 - t0)) as i64);
        let left = speed
            .filter(|s| *s != 0 && phase == DownloadPhase::Download)
            .map(|s| ((self.total - self.done) as f64 / s as f64) as i64);
        let progress = DownloadProgress {
            schema: 1,
            phase,
            release_version: self.release.clone(),
            bytes_done: self.done,
            bytes_total: self.total,
            speed_bytes_per_s: speed,
            seconds_left: left,
        };
        let _ = record::shared_json(&self.path, &progress, false);
    }

    pub(super) fn finish(&mut self, phase: DownloadPhase) {
        self.publish(phase, true);
    }
}

/// A source of package files: the owner's local directory or the release channel over HTTPS.
pub(super) enum Source {
    Local(PathBuf),
    Remote { base: String, hosts: Vec<String> },
}

pub(super) enum Stream {
    File(File),
    Http(Response),
}

impl Stream {
    fn read(&mut self, limit: usize, cancellable: bool, deadline: f64) -> Result<Vec<u8>> {
        match self {
            Stream::File(file) => {
                if cancellable && CANCELLED.load(Ordering::SeqCst) {
                    return Err(Raise::Net(Net::Cancelled));
                }
                let mut out = Vec::new();
                Read::by_ref(file)
                    .take(limit as u64)
                    .read_to_end(&mut out)?;
                Ok(out)
            }
            Stream::Http(response) => response
                .read(limit, cancellable, deadline)
                .map_err(Raise::Net),
        }
    }
}

/// `str(directory / name)` as pathlib spells it (no empty or `.` components).
pub(super) fn pathlib(directory: &Path, name: &str) -> PathBuf {
    let text = directory.to_string_lossy();
    let mut out = String::new();
    if text.starts_with('/') {
        out.push('/');
    }
    let parts: Vec<&str> = text
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .chain([name])
        .collect();
    out.push_str(&parts.join("/"));
    PathBuf::from(out)
}

impl Source {
    /// `get(name)`: the opened response or file.
    pub(super) fn get(&self, io: &dyn Io, name: &str, cancellable: bool) -> Result<Stream> {
        match self {
            Source::Remote { base, hosts } => {
                io.fetch(&format!("{base}{name}"), hosts, cancellable)
            }
            Source::Local(directory) => {
                let path = pathlib(directory, name);
                let file = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(&path)
                    .map_err(|e| Raise::os(e, &path))?;
                let meta = file.metadata()?;
                if !meta.file_type().is_file() {
                    return Err(Raise::value("local_package_regular_files_required"));
                }
                Ok(Stream::File(file))
            }
        }
    }
}

/// How long a copy may take.
#[derive(Clone, Copy)]
pub(super) enum Limit {
    /// Seconds for the whole.
    Whole(f64),
    /// Seconds for every so many bytes: a slow connection ends, a stalled one does not hold the player
    /// awake.
    Progress(f64, i64),
}

/// At most `maximum` bytes (exactly `exact`), within `limit`, keeping the
/// reserve; returns the count and the SHA-256. Interrupted bytes stay for explicit diagnostics.
#[allow(clippy::too_many_arguments)]
pub(super) fn copy_stream(
    io: &dyn Io,
    source: &mut Stream,
    destination: &Path,
    maximum: i64,
    exact: Option<i64>,
    limit: Limit,
    cancellable: bool,
    mut report: impl FnMut(i64),
) -> Result<(i64, String)> {
    let mut digest = Sha256::new();
    let mut stream = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(destination)
        .map_err(|e| Raise::os(e, destination))?;
    let mut count: i64 = 0;
    let (seconds, step) = match limit {
        Limit::Whole(seconds) => (seconds, i64::MAX),
        Limit::Progress(seconds, step) => (seconds, step),
    };
    let mut deadline = clock::monotonic() + seconds;
    let mut reached = 0;
    loop {
        if clock::monotonic() >= deadline {
            return Err(Raise::value("download_deadline"));
        }
        let want = step.min(1024 * 1024).min(maximum - count + 1).max(0) as usize;
        let chunk = match source.read(want, cancellable, deadline) {
            Err(Raise::Net(Net::Timeout)) if clock::monotonic() >= deadline => {
                return Err(Raise::value("download_deadline"));
            }
            read => read?,
        };
        if chunk.is_empty() {
            break;
        }
        count += chunk.len() as i64;
        if count - reached >= step {
            reached = count;
            deadline = clock::monotonic() + seconds;
        }
        if count > maximum {
            return Err(Raise::value("download_size_limit"));
        }
        free(io, &stream, chunk.len() as i128)?;
        stream.write_all(&chunk)?;
        digest.update(&chunk);
        report(count);
    }
    if exact.is_some_and(|e| e != count) {
        return Err(Raise::value("incomplete_download"));
    }
    stream.sync_all()?;
    Ok((count, digest.hexdigest()))
}

/// Whether the clock is ready for TLS (and entropy is), waiting for it while the network is Online:
/// right after the join the first NTP answer is still on its way. Without a network no answer can
/// come, so that fails at once.
pub(super) fn wait_for_clock(root: &Root, io: &dyn Io) -> bool {
    let ready = || {
        let clock = io.time_status(root);
        clock.tls_ready && clock.entropy_ready == Some(true)
    };
    let deadline = root.clock().monotonic() + io.clock_wait();
    while !ready() {
        if !published::read(root).online() || root.clock().monotonic() >= deadline {
            return false;
        }
        root.clock().sleep(Duration::from_secs(1));
    }
    true
}

/// True once Wi-Fi is Online (DNS answered), waiting at most `seconds`.
pub(super) fn wait_online(root: &Root, seconds: f64) -> bool {
    let deadline = root.clock().monotonic() + seconds;
    while !published::read(root).online() {
        if root.clock().monotonic() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    true
}
