//! Song requests submitted from the singer page, waiting for kroak-time.
//!
//! This module is the request store. kroak-time pulls from it through the
//! contract-driven request server in `contract.rs`, the same way it pulls
//! from wcis-helper.
//!
//! Requests are persisted to `song-requests.json` in the data folder
//! so a ticker restart mid-show doesn't lose ones kroak-time hasn't taken yet.

use serde::{Deserialize, Serialize};
use crate::state::{HostStatus, KaraokeState, RequestStatus, Singer};
use std::sync::{Arc, RwLock};

pub const STORE_FILE: &str = "song-requests.json";

/// The request source `id` kroak-time-pro reports this ticker's requests
/// under, unless the contract file names another.
pub const DEFAULT_SOURCE_ID: &str = "kroak-time-ticker";

/// Longest artist/title/name accepted from the public form.
pub const MAX_FIELD_LEN: usize = 120;
/// Longest free-text comment accepted from the public form.
pub const MAX_COMMENT_LEN: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SongRequest {
    pub request_id: i64,
    pub singer: String,
    pub artist: String,
    pub title: String,
    /// Semitones, -6..=6; 0 = original key.
    pub key_change: i32,
    /// Unix seconds.
    pub request_time: i64,
    /// Canonical per-device id from the singer page (persisted in the
    /// phone's localStorage). Identical across requests from one phone even
    /// when they're under different singer names.
    pub device_id: String,
    /// Browser fingerprint hash, recorded alongside as a secondary signal.
    #[serde(default)]
    pub fingerprint: String,
    /// Whether the song was picked from the catalog (vs. typed freehand).
    #[serde(default)]
    pub in_catalog: bool,
    /// Optional free-text note from the requester; empty if none.
    #[serde(default)]
    pub comment: String,
}

impl SongRequest {
    /// Short, human-checkable device code for the host, e.g. "K3F9".
    /// Derived from the device id so it's stable across requests.
    pub fn device_code(&self) -> String {
        device_code(&self.device_id)
    }
}

pub fn device_code(device_id: &str) -> String {
    // FNV-1a, then 4 chars of an unambiguous base-32 alphabet (no 0/O/1/I).
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let mut h: u64 = 0xcbf29ce484222325;
    for b in device_id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    (0..4).map(|i| ALPHABET[((h >> (i * 5)) & 31) as usize] as char).collect()
}

/// Lowercase letters and digits only, so "Rein me in" / "Rein Me In!" and
/// "Eva & Summer" / "eva &summer" compare equal.
fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How long a request stays on its singer's "Your requests" list and in the
/// host's TUI list — about a night.
pub const HISTORY_SECS: i64 = 12 * 3600;

/// Upper bound on remembered requests, whatever the windows.
const MAX_SENT: usize = 1000;

/// A note from the host to whoever sent a request, shown on their phone.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HostMessage {
    pub text: String,
    /// Unix seconds.
    pub time: i64,
    /// The singer closed it on their phone. A new message starts unread.
    #[serde(default)]
    pub dismissed: bool,
}

/// A request that was accepted, kept after kroak-time has taken it (which
/// happens within seconds) so its singer can follow it, the host can reply
/// to it, and a resend of the same song can be recognised.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Sent {
    #[serde(default)]
    request_id: i64,
    device_id: String,
    singer_key: String,
    song_key: String,
    singer: String,
    #[serde(default)]
    artist: String,
    title: String,
    time: i64,
    /// kroak-time has taken it off the ticker.
    #[serde(default)]
    taken: bool,
    /// Seen on stage: kroak-time's current singer, playing this song.
    #[serde(default)]
    on_stage: bool,
    /// Was on stage and has since finished.
    #[serde(default)]
    sung: bool,
    /// The singer removed it from their phone.
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    message: Option<HostMessage>,
    /// The last status kroak-time-pro reported for it by id, kept so a sung,
    /// deleted or dismissed request stays so once kroak-time-pro stops listing
    /// it (a restart starts a new session there).
    #[serde(default)]
    host: Option<HostRecord>,
}

/// What kroak-time-pro last said about a request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct HostRecord {
    status: HostStatus,
    /// The song actually queued for it, with the library's names.
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

impl HostRecord {
    fn of(r: &RequestStatus) -> Self {
        Self { status: r.status, artist: r.artist.clone(), title: r.title.clone() }
    }

    /// Final as far as the ticker is concerned: kept after kroak-time-pro
    /// stops listing the request.
    fn is_final(&self) -> bool {
        matches!(self.status, HostStatus::Sung | HostStatus::Deleted | HostStatus::Dismissed)
    }
}

/// kroak-time-pro's entry for request `id`, if it sent one this build knows.
fn live_entry<'a>(state: &'a KaraokeState, source: &str, id: i64) -> Option<&'a RequestStatus> {
    state
        .requests
        .iter()
        .find(|r| r.request_id == id && r.source == source && r.status != HostStatus::Unknown)
}

impl Sent {
    /// The host turned it down or took its song off the list (per
    /// kroak-time-pro): it no longer blocks asking for the song again.
    fn closed(&self) -> bool {
        self.host.as_ref().is_some_and(|h| matches!(h.status, HostStatus::Deleted | HostStatus::Dismissed))
    }

    /// The stage kroak-time-pro's status gives. Up next and on hold come from
    /// where the act stands in the rotation, as they would by matching.
    fn host_stage(h: &RequestStatus, st: &KaraokeState) -> (Stage, Option<i64>) {
        match h.status {
            HostStatus::Pending | HostStatus::Unknown => (Stage::WithHost, None),
            HostStatus::OnStage => (Stage::OnNow, None),
            HostStatus::Sung => (Stage::Sung, None),
            HostStatus::Deleted => (Stage::Deleted, None),
            HostStatus::Dismissed => (Stage::Dismissed, None),
            HostStatus::Held => (Stage::OnHold, None),
            HostStatus::Queued => {
                let Some(act) = h.act.as_deref() else { return (Stage::Queued, h.sings_in_secs) };
                // The act, with this as its next song.
                let is_next = |s: &Singer| s.name == act && h.title.is_some() && s.next_song_title == h.title;
                if let Some(cur) = st.current_singer.as_ref().filter(|s| !st.is_playing && is_next(s)) {
                    return (Stage::UpNext, h.sings_in_secs.or(cur.sings_in_secs));
                }
                if let Some(next) = st.next_up.as_ref().filter(|s| is_next(s)) {
                    return (Stage::UpNext, h.sings_in_secs.or(next.sings_in_secs));
                }
                if st.waiting.iter().any(|s| s.name == act) {
                    return (Stage::OnHold, h.sings_in_secs);
                }
                (Stage::Queued, h.sings_in_secs)
            }
        }
    }

    /// Whether `s` (a singer in kroak-time's state) is this request: same
    /// singer (one name may contain the other, as hosts often shorten
    /// "Eva And Summer" to "Eva") with this as their next song.
    fn is(&self, s: &Singer) -> bool {
        let name = norm(&s.name);
        let me = &self.singer_key;
        let name_ok = !name.is_empty() && !me.is_empty() && (name.contains(me.as_str()) || me.contains(name.as_str()));
        let title = norm(&self.title);
        name_ok && !title.is_empty() && s.next_song_title.as_deref().map(norm).is_some_and(|t| t == title)
    }

    /// kroak-time-pro's status by id when it sends one; else the last final
    /// one it sent; else matching by singer and title (kroak-time, older
    /// kroak-time-pro builds).
    fn stage(&self, state: Option<&KaraokeState>, source: &str) -> (Stage, Option<i64>) {
        if self.cancelled {
            return (Stage::Cancelled, None);
        }
        if let Some(st) = state {
            if let Some(h) = live_entry(st, source, self.request_id) {
                return Self::host_stage(h, st);
            }
        }
        match self.host.as_ref().filter(|h| h.is_final()).map(|h| h.status) {
            Some(HostStatus::Sung) => return (Stage::Sung, None),
            Some(HostStatus::Deleted) => return (Stage::Deleted, None),
            Some(HostStatus::Dismissed) => return (Stage::Dismissed, None),
            _ => {}
        }
        if self.sung {
            return (Stage::Sung, None);
        }
        if let Some(st) = state {
            if let Some(cur) = st.current_singer.as_ref().filter(|s| self.is(s)) {
                return if st.is_playing { (Stage::OnNow, None) } else { (Stage::UpNext, cur.sings_in_secs) };
            }
            if let Some(next) = st.next_up.as_ref().filter(|s| self.is(s)) {
                return (Stage::UpNext, next.sings_in_secs);
            }
            if let Some(s) = st.rotation.iter().find(|s| self.is(s)) {
                return (Stage::Queued, s.sings_in_secs);
            }
            if let Some(s) = st.waiting.iter().find(|s| self.is(s)) {
                // A held act has no time, except the one coming back next.
                return (Stage::OnHold, s.sings_in_secs);
            }
        }
        if self.taken {
            (Stage::WithHost, None)
        } else {
            (Stage::Sent, None)
        }
    }

    fn tracked(&self, state: Option<&KaraokeState>, source: &str) -> Tracked {
        let (stage, sings_in_secs) = self.stage(state, source);
        // The song the host actually queued, when it isn't the one asked for
        // (a swap, another copy, the library's own title).
        let host = state
            .and_then(|st| live_entry(st, source, self.request_id))
            .map(HostRecord::of)
            .or_else(|| self.host.clone());
        let has_song = !matches!(stage, Stage::Sent | Stage::WithHost | Stage::Dismissed | Stage::Cancelled);
        let queued = host
            .filter(|_| has_song)
            .and_then(|h| Some((h.artist.unwrap_or_default(), h.title?)))
            .filter(|(artist, title)| {
                norm(title) != norm(&self.title)
                    || (!self.artist.is_empty() && !artist.is_empty() && norm(artist) != norm(&self.artist))
            });
        let (queued_artist, queued_title) = match queued {
            Some((a, t)) => (Some(a), Some(t)),
            None => (None, None),
        };
        let note = state
            .filter(|_| !self.cancelled)
            .and_then(|st| live_entry(st, source, self.request_id))
            .and_then(|h| h.message.as_deref())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(Into::into);
        Tracked {
            request_id: self.request_id,
            singer: self.singer.clone(),
            artist: self.artist.clone(),
            title: self.title.clone(),
            sent_at: self.time,
            stage,
            sings_in_secs,
            queued_artist,
            queued_title,
            note,
            message: self.message.clone(),
            device_code: device_code(&self.device_id),
        }
    }
}

/// Where a request has got to, as its singer sees it.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Waiting on the ticker for kroak-time to pick it up.
    Sent,
    /// kroak-time has it, but it isn't in the rotation as the singer's next
    /// song (not yet — or the host passed on it).
    WithHost,
    /// In the rotation as this singer's next song.
    Queued,
    /// This is the singer's next song, but their act is on hold (out of the
    /// rotation for now; kroak-time's `waiting` list).
    OnHold,
    UpNext,
    OnNow,
    Sung,
    /// kroak-time-pro: its song was deleted from the lists unsung (or its act
    /// left the rotation; it's queued again if the act comes back).
    Deleted,
    /// kroak-time-pro: the host turned it down without adding a song.
    Dismissed,
    /// The singer removed it. kroak-time isn't told yet: if it had already
    /// taken it, the host has to take it out by hand (the TUI shows these).
    Cancelled,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Cancelled => "CANCELLED",
            Stage::Deleted => "deleted",
            Stage::Dismissed => "dismissed",
            Stage::Sent => "sent",
            Stage::WithHost => "with host",
            Stage::Queued => "queued",
            Stage::OnHold => "on hold",
            Stage::UpNext => "up next",
            Stage::OnNow => "on now",
            Stage::Sung => "sung",
        }
    }
}

/// One of tonight's requests, as shown on its singer's phone and in the TUI.
#[derive(Debug, Clone, Serialize)]
pub struct Tracked {
    pub request_id: i64,
    pub singer: String,
    pub artist: String,
    pub title: String,
    /// Unix seconds.
    pub sent_at: i64,
    pub stage: Stage,
    /// kroak-time's estimate, while queued / up next.
    pub sings_in_secs: Option<i64>,
    /// kroak-time-pro: the song the host queued for it, when it differs from
    /// the one requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_title: Option<String>,
    /// kroak-time-pro's wording for a request that waits for something (its
    /// act is on hold, its song isn't there yet), while it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Typed by the host in the TUI.
    pub message: Option<HostMessage>,
    #[serde(skip)]
    pub device_code: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Persisted {
    next_id: i64,
    serial: i32,
    accepting: bool,
    requests: Vec<SongRequest>,
    #[serde(default)]
    sent: Vec<Sent>,
}

impl Default for Persisted {
    fn default() -> Self {
        Self { next_id: 1, serial: 1, accepting: true, requests: Vec::new(), sent: Vec::new() }
    }
}

#[derive(Clone)]
pub struct RequestStore {
    inner: Arc<RwLock<Persisted>>,
    /// kroak-time's latest state, for working out each request's stage.
    live: Arc<RwLock<Option<KaraokeState>>>,
    /// The `source` kroak-time-pro lists this ticker's requests under: the
    /// request contract's `id`.
    source: Arc<RwLock<String>>,
    /// Tests run in memory and never touch STORE_FILE.
    persistent: bool,
}

#[derive(Debug, PartialEq)]
pub enum SubmitError {
    NotAccepting,
    TooManyPending(usize),
    /// Same song already sent from this phone or under this singer name.
    Duplicate { singer: String, title: String, secs_ago: i64 },
}

#[derive(Debug, PartialEq)]
pub enum CancelError {
    /// Not this phone's, already removed, or too old to remember.
    NotFound,
    /// It's been on stage; nothing left to remove.
    AlreadySung,
}

/// What a cancel removed, for the log.
#[derive(Debug, PartialEq)]
pub struct Cancelled {
    pub singer: String,
    pub title: String,
    /// kroak-time had already taken it, so the host must remove it there.
    pub was_taken: bool,
}

pub struct NewRequest {
    pub singer: String,
    pub artist: String,
    pub title: String,
    pub key_change: i32,
    pub device_id: String,
    pub fingerprint: String,
    pub in_catalog: bool,
    pub comment: String,
}

impl RequestStore {
    pub fn load() -> Self {
        let persisted = std::fs::read_to_string(crate::paths::file(STORE_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self { inner: Arc::new(RwLock::new(persisted)), live: Arc::default(), source: default_source(), persistent: true }
    }

    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        Self {
            inner: Arc::new(RwLock::new(Persisted::default())),
            live: Arc::default(),
            source: default_source(),
            persistent: false,
        }
    }

    /// Sets the source id kroak-time-pro reports these requests under (the
    /// request contract's `id`).
    pub fn set_source(&self, id: &str) {
        *self.source.write().unwrap() = id.to_string();
    }

    #[cfg(test)]
    pub fn accepting(&self) -> bool {
        self.inner.read().unwrap().accepting
    }

    pub fn set_accepting(&self, accepting: bool) {
        let mut s = self.inner.write().unwrap();
        if s.accepting != accepting {
            s.accepting = accepting;
            self.persist(&s);
        }
    }

    pub fn serial(&self) -> i32 {
        self.inner.read().unwrap().serial
    }

    pub fn list(&self) -> Vec<SongRequest> {
        self.inner.read().unwrap().requests.clone()
    }

    /// kroak-time taking a request off the ticker.
    pub fn delete(&self, request_id: i64) {
        let mut s = self.inner.write().unwrap();
        if let Some(pos) = s.requests.iter().position(|r| r.request_id == request_id) {
            s.requests.remove(pos);
            if let Some(x) = s.sent.iter_mut().find(|x| x.request_id == request_id) {
                x.taken = true;
            }
            bump_serial(&mut s);
            self.persist(&s);
        }
    }

    /// Feeds in kroak-time's latest state: notes which requests have been on
    /// stage and which have since been sung.
    ///
    /// A song leaves the stage when its act stops being current, or stays
    /// current with no song loaded (Stop with only one act; a pause keeps the
    /// song loaded, so it has a position). It counts as sung unless kroak-time
    /// put it back on the act's list (stopped or skipped before 60 s), in which
    /// case the act still has it as their next song. A song queued twice in a
    /// row for the same act looks the same, and shows as queued until the
    /// second one is sung.
    ///
    /// A request kroak-time-pro reports by id takes all of that from its
    /// status instead, and its status is remembered; a sung, deleted or
    /// dismissed one stays so after kroak-time-pro stops listing it.
    pub fn observe(&self, state: KaraokeState) {
        let source = self.source.read().unwrap().clone();
        let mut s = self.inner.write().unwrap();
        let mut changed = false;
        let unloaded = !state.is_playing && state.song_position_ms.is_none();
        for x in s.sent.iter_mut().filter(|x| !x.cancelled) {
            if let Some(h) = live_entry(&state, &source, x.request_id) {
                let rec = HostRecord::of(h);
                // Listed means kroak-time-pro has taken it off the ticker.
                let flags = (true, h.status == HostStatus::OnStage, h.status == HostStatus::Sung);
                if x.host.as_ref() != Some(&rec) || (x.taken, x.on_stage, x.sung) != flags {
                    x.host = Some(rec);
                    (x.taken, x.on_stage, x.sung) = flags;
                    changed = true;
                }
                continue;
            }
            if x.sung || x.host.as_ref().is_some_and(HostRecord::is_final) {
                continue;
            }
            let current = state.current_singer.as_ref().is_some_and(|c| x.is(c));
            if current && state.is_playing && !x.on_stage {
                x.on_stage = true;
                x.taken = true;
                changed = true;
            } else if x.on_stage && (!current || unloaded) {
                let back_on_list = state
                    .rotation
                    .iter()
                    .chain(&state.waiting)
                    .chain(state.next_up.as_ref())
                    .chain(state.current_singer.as_ref())
                    .any(|s| x.is(s));
                if back_on_list {
                    x.on_stage = false;
                } else {
                    x.sung = true;
                }
                changed = true;
            }
        }
        if changed {
            self.persist(&s);
        }
        *self.live.write().unwrap() = Some(state);
    }

    /// The requests sent from one phone in the last `HISTORY_SECS`, newest
    /// first — minus ones it removed, and minus messages it dismissed.
    pub fn for_device(&self, device_id: &str) -> Vec<Tracked> {
        let mut list = self.tracked(unix_now(), |x| x.device_id == device_id && !x.cancelled);
        for t in &mut list {
            if t.message.as_ref().is_some_and(|m| m.dismissed) {
                t.message = None;
            }
        }
        list
    }

    /// The singer removing one of their requests from their phone. If
    /// kroak-time hasn't picked it up yet it never will; if it has, the
    /// request shows as cancelled in the TUI for the host to take out.
    pub fn cancel(&self, device_id: &str, request_id: i64) -> Result<Cancelled, CancelError> {
        let mut s = self.inner.write().unwrap();
        let x = s
            .sent
            .iter_mut()
            .find(|x| x.request_id == request_id && x.device_id == device_id && !x.cancelled)
            .ok_or(CancelError::NotFound)?;
        if x.on_stage || x.sung {
            return Err(CancelError::AlreadySung);
        }
        x.cancelled = true;
        // Turned down or deleted already: nothing for the host to remove.
        let was_taken = x.taken && !x.closed();
        let info = Cancelled { singer: x.singer.clone(), title: x.title.clone(), was_taken };
        if let Some(pos) = s.requests.iter().position(|r| r.request_id == request_id) {
            s.requests.remove(pos);
            bump_serial(&mut s);
        }
        self.persist(&s);
        Ok(info)
    }

    /// The singer closing the host's message on their phone.
    pub fn dismiss_message(&self, device_id: &str, request_id: i64) -> bool {
        let mut s = self.inner.write().unwrap();
        let Some(m) = s
            .sent
            .iter_mut()
            .find(|x| x.request_id == request_id && x.device_id == device_id)
            .and_then(|x| x.message.as_mut())
        else {
            return false;
        };
        m.dismissed = true;
        self.persist(&s);
        true
    }

    /// All requests from the last `HISTORY_SECS`, newest first.
    pub fn recent(&self) -> Vec<Tracked> {
        self.tracked(unix_now(), |_| true)
    }

    fn tracked(&self, now: i64, keep: impl Fn(&Sent) -> bool) -> Vec<Tracked> {
        let source = self.source.read().unwrap().clone();
        let s = self.inner.read().unwrap();
        let live = self.live.read().unwrap();
        s.sent
            .iter()
            .rev()
            .filter(|x| now - x.time < HISTORY_SECS && keep(x))
            .map(|x| x.tracked(live.as_ref(), &source))
            .collect()
    }

    /// Sets (or, with empty `text`, clears) the host's note on a request.
    /// False if the request is no longer remembered.
    pub fn set_message(&self, request_id: i64, text: &str) -> bool {
        let mut s = self.inner.write().unwrap();
        let Some(x) = s.sent.iter_mut().find(|x| x.request_id == request_id) else {
            return false;
        };
        let text: String = text.trim().chars().take(MAX_COMMENT_LEN).collect();
        x.message = (!text.is_empty()).then(|| HostMessage { text, time: unix_now(), dismissed: false });
        self.persist(&s);
        true
    }

    /// Adds a request; `max_pending_per_device` = 0 means unlimited.
    /// `duplicate_window_secs` = 0 turns off the repeat-song check.
    pub fn submit(
        &self,
        req: NewRequest,
        max_pending_per_device: usize,
        duplicate_window_secs: i64,
    ) -> Result<SongRequest, SubmitError> {
        self.submit_at(req, max_pending_per_device, duplicate_window_secs, unix_now())
    }

    fn submit_at(
        &self,
        req: NewRequest,
        max_pending_per_device: usize,
        duplicate_window_secs: i64,
        now: i64,
    ) -> Result<SongRequest, SubmitError> {
        let mut s = self.inner.write().unwrap();
        if !s.accepting {
            return Err(SubmitError::NotAccepting);
        }
        if max_pending_per_device > 0 {
            let pending = s.requests.iter().filter(|r| r.device_id == req.device_id).count();
            if pending >= max_pending_per_device {
                return Err(SubmitError::TooManyPending(pending));
            }
        }

        let singer_key = norm(&req.singer);
        let song_key = format!("{}|{}", norm(&req.artist), norm(&req.title));
        s.sent.retain(|x| now - x.time < HISTORY_SECS.max(duplicate_window_secs));
        // Once sung (or removed by the singer, or turned down or deleted by
        // the host), asking for it again is a real new request.
        if let Some(prev) = s.sent.iter().find(|x| {
            now - x.time < duplicate_window_secs
                && !x.sung
                && !x.cancelled
                && !x.closed()
                && x.song_key == song_key
                && (x.device_id == req.device_id || x.singer_key == singer_key)
        }) {
            return Err(SubmitError::Duplicate {
                singer: prev.singer.clone(),
                title: prev.title.clone(),
                secs_ago: now - prev.time,
            });
        }

        let r = SongRequest {
            request_id: s.next_id,
            singer: req.singer,
            artist: req.artist,
            title: req.title,
            key_change: req.key_change,
            request_time: now,
            device_id: req.device_id,
            fingerprint: req.fingerprint,
            in_catalog: req.in_catalog,
            comment: req.comment,
        };
        s.next_id += 1;
        if s.sent.len() >= MAX_SENT {
            s.sent.remove(0);
        }
        s.sent.push(Sent {
            request_id: r.request_id,
            device_id: r.device_id.clone(),
            singer_key,
            song_key,
            singer: r.singer.clone(),
            artist: r.artist.clone(),
            title: r.title.clone(),
            time: now,
            taken: false,
            on_stage: false,
            sung: false,
            cancelled: false,
            message: None,
            host: None,
        });
        s.requests.push(r.clone());
        bump_serial(&mut s);
        self.persist(&s);
        Ok(r)
    }

    fn persist(&self, s: &Persisted) {
        if !self.persistent {
            return;
        }
        match serde_json::to_vec_pretty(s) {
            Ok(json) => {
                if let Err(e) = std::fs::write(crate::paths::file(STORE_FILE), json) {
                    tracing::warn!("Couldn't write {STORE_FILE}: {e}");
                }
            }
            Err(e) => tracing::warn!("Couldn't serialize song requests: {e}"),
        }
    }
}

fn default_source() -> Arc<RwLock<String>> {
    Arc::new(RwLock::new(DEFAULT_SOURCE_ID.to_string()))
}

fn bump_serial(s: &mut Persisted) {
    s.serial = if s.serial == i32::MAX { 2 } else { s.serial + 1 };
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_req(device: &str) -> NewRequest {
        NewRequest {
            singer: "Alice".into(),
            artist: "Kings of Leon".into(),
            title: "Sex on Fire".into(),
            key_change: -2,
            device_id: device.into(),
            fingerprint: "fp".into(),
            in_catalog: true,
            comment: String::new(),
        }
    }

    #[test]
    fn per_device_limit_and_accepting() {
        let store = RequestStore::in_memory();
        store.submit(new_req("dev-a"), 2, 0).unwrap();
        store.submit(new_req("dev-a"), 2, 0).unwrap();
        assert_eq!(store.submit(new_req("dev-a"), 2, 0).unwrap_err(), SubmitError::TooManyPending(2));
        assert!(store.submit(new_req("dev-b"), 2, 0).is_ok());

        store.set_accepting(false);
        assert_eq!(store.submit(new_req("dev-c"), 0, 0).unwrap_err(), SubmitError::NotAccepting);
    }

    #[test]
    fn delete_bumps_serial() {
        let store = RequestStore::in_memory();
        let r = store.submit(new_req("dev-a"), 0, 0).unwrap();
        let before = store.serial();
        store.delete(r.request_id);
        assert_ne!(store.serial(), before);
        assert!(store.list().is_empty());
    }

    #[test]
    fn device_code_is_stable_and_short() {
        assert_eq!(device_code("abc"), device_code("abc"));
        assert_ne!(device_code("abc"), device_code("abd"));
        assert_eq!(device_code("abc").len(), 4);
    }

    const HOUR: i64 = 3600;

    #[test]
    fn resend_after_kroak_time_took_it_is_refused() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id); // kroak-time took it
        let mut again = new_req("dev-a");
        again.title = "sex on fire!".into(); // retyped, different case/punctuation
        assert_eq!(
            store.submit_at(again, 0, 6 * HOUR, 1040).unwrap_err(),
            SubmitError::Duplicate { singer: "Alice".into(), title: "Sex on Fire".into(), secs_ago: 40 }
        );
    }

    #[test]
    fn same_name_on_another_phone_is_refused_but_other_people_are_not() {
        let store = RequestStore::in_memory();
        store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let mut friend = new_req("dev-b");
        friend.singer = "alice ".into();
        assert!(matches!(store.submit_at(friend, 0, 6 * HOUR, 1010), Err(SubmitError::Duplicate { .. })));
        let mut bob = new_req("dev-c");
        bob.singer = "Bob".into();
        assert!(store.submit_at(bob, 0, 6 * HOUR, 1020).is_ok());
    }

    #[test]
    fn different_song_and_expired_window_are_allowed() {
        let store = RequestStore::in_memory();
        store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let mut other = new_req("dev-a");
        other.title = "Use Somebody".into();
        assert!(store.submit_at(other, 0, 6 * HOUR, 1010).is_ok());
        assert!(store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000 + 6 * HOUR).is_ok());
    }

    #[test]
    fn window_zero_allows_repeats() {
        let store = RequestStore::in_memory();
        store.submit_at(new_req("dev-a"), 0, 0, 1000).unwrap();
        assert!(store.submit_at(new_req("dev-a"), 0, 0, 1001).is_ok());
    }

    #[test]
    fn old_store_file_without_sent_still_loads() {
        let p: Persisted = serde_json::from_str(r#"{"next_id":81,"serial":161,"accepting":true,"requests":[]}"#).unwrap();
        assert!(p.sent.is_empty());
    }

    fn singer(name: &str, title: &str) -> Singer {
        Singer {
            name: name.into(),
            next_song_artist: Some("Kings of Leon".into()),
            next_song_title: Some(title.into()),
            next_song_duration_ms: None,
            is_current: false,
            sings_in_secs: Some(600),
            sings_at: None,
            past_end_time: false,
            number: None,
        }
    }

    fn state(current: Option<Singer>, next: Option<Singer>, rotation: Vec<Singer>, playing: bool) -> KaraokeState {
        KaraokeState {
            current_singer: current,
            next_up: next,
            rotation,
            waiting: Vec::new(),
            singer_count: 0,
            is_playing: playing,
            status: String::new(),
            queue_duration_secs: 0,
            // kroak-time sends a position only while a song is loaded.
            song_position_ms: playing.then_some(30_000),
            song_duration_ms: None,
            playback_rate: None,
            requests: Vec::new(),
            catalog_serial: None,
        }
    }

    /// `current`'s song loaded but paused.
    fn paused(current: Singer, rotation: Vec<Singer>) -> KaraokeState {
        KaraokeState { song_position_ms: Some(30_000), ..state(Some(current), None, rotation, false) }
    }

    fn stage_of(store: &RequestStore, device: &str) -> Stage {
        store.tracked(1000, |x| x.device_id == device)[0].stage
    }

    #[test]
    fn a_request_follows_kroak_time_from_sent_to_sung() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sent);

        store.delete(r.request_id);
        assert_eq!(stage_of(&store, "dev-a"), Stage::WithHost);

        // The host shortened the name and the title's case differs.
        let me = || singer("ALICE", "sex on fire");
        store.observe(state(None, None, vec![me()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
        assert_eq!(store.tracked(1000, |_| true)[0].sings_in_secs, Some(600));

        store.observe(state(None, Some(me()), vec![me()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);

        store.observe(state(Some(me()), None, vec![me()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnNow);

        // Paused mid-song: still on stage, not sung.
        store.observe(paused(me(), vec![me()]));
        assert_ne!(stage_of(&store, "dev-a"), Stage::Sung);
        assert_eq!(store.cancel("dev-a", r.request_id).unwrap_err(), CancelError::AlreadySung);

        store.observe(state(Some(singer("Bob", "Mr Brightside")), None, vec![], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);

        // Sung, so asking for it again is a new request, not a duplicate.
        assert!(store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1100).is_ok());
    }

    #[test]
    fn someone_else_with_the_song_is_not_a_match() {
        let store = RequestStore::in_memory();
        store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.observe(state(Some(singer("Bob", "Sex on Fire")), None, vec![], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sent);
    }

    #[test]
    fn host_messages_reach_only_that_phone() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.submit_at(new_req("dev-b"), 0, 0, 1000).unwrap();
        assert!(store.set_message(r.request_id, "  Not in the catalog  "));
        assert_eq!(store.tracked(1000, |x| x.device_id == "dev-a")[0].message.as_ref().unwrap().text, "Not in the catalog");
        assert!(store.tracked(1000, |x| x.device_id == "dev-b")[0].message.is_none());
        assert!(store.set_message(r.request_id, ""));
        assert!(store.tracked(1000, |x| x.device_id == "dev-a")[0].message.is_none());
        assert!(!store.set_message(9999, "hello"));
    }

    #[test]
    fn cancelling_before_kroak_time_takes_it_withdraws_it() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let serial = store.serial();
        // Another phone can't cancel it.
        assert_eq!(store.cancel("dev-b", r.request_id).unwrap_err(), CancelError::NotFound);
        let c = store.cancel("dev-a", r.request_id).unwrap();
        assert!(!c.was_taken);
        assert!(store.list().is_empty(), "kroak-time must never see it");
        assert_ne!(store.serial(), serial);
        // Gone from the phone, flagged for the host, and can be asked for again.
        assert!(store.tracked(1000, |x| x.device_id == "dev-a" && !x.cancelled).is_empty());
        assert_eq!(store.tracked(1000, |_| true)[0].stage, Stage::Cancelled);
        assert!(store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1010).is_ok());
        assert_eq!(store.cancel("dev-a", r.request_id).unwrap_err(), CancelError::NotFound);
    }

    #[test]
    fn cancelling_after_kroak_time_took_it_is_flagged_and_sung_ones_cant_be() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        assert!(store.cancel("dev-a", r.request_id).unwrap().was_taken);

        let mut other = new_req("dev-a");
        other.title = "Use Somebody".into();
        let r2 = store.submit_at(other, 0, 6 * HOUR, 1000).unwrap();
        store.observe(state(Some(singer("Alice", "Use Somebody")), None, vec![], true));
        assert_eq!(store.cancel("dev-a", r2.request_id).unwrap_err(), CancelError::AlreadySung);
    }

    #[test]
    fn dismissed_messages_leave_the_phone_but_not_the_host_list() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        assert!(!store.dismiss_message("dev-a", r.request_id), "nothing to dismiss yet");
        store.set_message(r.request_id, "Come see Wolf");
        assert!(!store.dismiss_message("dev-b", r.request_id));
        assert!(store.dismiss_message("dev-a", r.request_id));
        assert!(store.tracked(1000, |_| true)[0].message.as_ref().unwrap().dismissed);
        // A new message starts unread.
        store.set_message(r.request_id, "You're coming up");
        assert!(!store.tracked(1000, |_| true)[0].message.as_ref().unwrap().dismissed);
    }

    #[test]
    fn the_phone_list_hides_dismissed_messages_and_cancelled_requests() {
        let store = RequestStore::in_memory();
        let a = store.submit(new_req("dev-a"), 0, 6 * HOUR).unwrap();
        let mut other = new_req("dev-a");
        other.title = "Use Somebody".into();
        let b = store.submit(other, 0, 6 * HOUR).unwrap();
        store.set_message(a.request_id, "Come see Wolf");
        assert!(store.for_device("dev-a").iter().any(|t| t.message.is_some()));
        store.dismiss_message("dev-a", a.request_id);
        store.cancel("dev-a", b.request_id).unwrap();
        let mine = store.for_device("dev-a");
        assert_eq!(mine.len(), 1);
        assert!(mine[0].message.is_none());
        assert_eq!(store.recent().len(), 2, "the host still sees both");
    }

    fn alice() -> Singer {
        singer("Alice", "Sex on Fire")
    }

    fn bob() -> Singer {
        singer("Bob", "Mr Brightside")
    }

    /// A request that's been on stage, for the stop / skip / end tests.
    fn on_stage(store: &RequestStore) -> i64 {
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        store.observe(state(Some(alice()), None, vec![alice(), bob()], true));
        assert_eq!(stage_of(store, "dev-a"), Stage::OnNow);
        r.request_id
    }

    /// `state` with `held` on hold (kroak-time-pro's held acts, sent as `waiting`).
    fn with_held(mut st: KaraokeState, held: Vec<Singer>) -> KaraokeState {
        st.waiting = held;
        st
    }

    #[test]
    fn a_held_act_shows_on_hold_and_queued_again_when_unheld() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        let held = Singer { sings_in_secs: None, ..alice() };
        store.observe(with_held(state(Some(bob()), None, vec![bob()], false), vec![held]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnHold);
        assert_eq!(store.tracked(1000, |_| true)[0].sings_in_secs, None);
        // Still the singer's to remove.
        assert!(store.cancel("dev-a", r.request_id).is_ok());

        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        store.observe(with_held(state(Some(bob()), None, vec![bob()], false), vec![alice()]));
        // Unheld: back in the rotation.
        store.observe(state(Some(bob()), None, vec![bob(), alice()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
    }

    #[test]
    fn stopped_early_then_held_is_not_sung() {
        let store = RequestStore::in_memory();
        on_stage(&store);
        // Stopped before 60 s and held: the song is back on her list, in the hold.
        store.observe(with_held(state(Some(bob()), None, vec![bob()], false), vec![alice()]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnHold);
        // Unheld and sung to the end this time.
        store.observe(state(Some(alice()), None, vec![bob(), alice()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnNow);
        let next = singer("Alice", "Use Somebody");
        store.observe(with_held(state(Some(bob()), None, vec![bob()], false), vec![next]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
    }

    #[test]
    fn an_older_kroak_time_without_waiting_still_parses() {
        let json = r#"{"current_singer":null,"next_up":null,"rotation":[],"singer_count":0,"is_playing":false,"status":"ok"}"#;
        let st: KaraokeState = serde_json::from_str(json).unwrap();
        assert!(st.waiting.is_empty());
    }

    #[test]
    fn stopped_early_goes_back_on_the_list_and_on_again_when_replayed() {
        let store = RequestStore::in_memory();
        let id = on_stage(&store);
        // Stop before 60 s: Bob is up, Alice has the same song next again.
        store.observe(state(Some(bob()), Some(alice()), vec![alice(), bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);
        // Play after Stop gives it back to Alice.
        store.observe(state(Some(alice()), None, vec![alice(), bob()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnNow);
        // This time she sings it to the end.
        let next = singer("Alice", "Use Somebody");
        store.observe(state(Some(bob()), Some(next.clone()), vec![next, bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
        assert_eq!(store.cancel("dev-a", id).unwrap_err(), CancelError::AlreadySung);
    }

    #[test]
    fn stopped_early_can_be_cancelled_again() {
        let store = RequestStore::in_memory();
        let id = on_stage(&store);
        store.observe(state(Some(bob()), Some(alice()), vec![alice(), bob()], false));
        assert!(store.cancel("dev-a", id).unwrap().was_taken);
    }

    #[test]
    fn skipped_early_waits_behind_the_next_act() {
        let store = RequestStore::in_memory();
        on_stage(&store);
        // Bob is on and playing; Alice waits with the same song.
        store.observe(state(Some(bob()), Some(alice()), vec![bob(), alice()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);
        // Further back in the line, it's queued.
        let carol = singer("Carol", "Valerie");
        store.observe(state(Some(bob()), Some(carol.clone()), vec![bob(), carol, alice()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
    }

    #[test]
    fn stopped_with_only_one_act_goes_back_on_the_list() {
        let store = RequestStore::in_memory();
        let id = on_stage(&store);
        // Alice is still the act up, with nothing loaded.
        store.observe(state(Some(alice()), None, vec![alice()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);
        assert!(store.cancel("dev-a", id).is_ok());
    }

    #[test]
    fn ended_or_stopped_late_is_sung() {
        // Her next song differs.
        let store = RequestStore::in_memory();
        on_stage(&store);
        let next = singer("Alice", "Use Somebody");
        store.observe(state(Some(bob()), Some(next.clone()), vec![next, bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);

        // Nothing left on her list.
        let mut done = alice();
        done.next_song_title = None;
        done.next_song_artist = None;
        let store = RequestStore::in_memory();
        on_stage(&store);
        store.observe(state(Some(bob()), Some(done.clone()), vec![done.clone(), bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);

        // The only act, with nothing left.
        let store = RequestStore::in_memory();
        on_stage(&store);
        store.observe(state(Some(done.clone()), None, vec![done], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
    }

    #[test]
    fn removed_from_the_rotation_when_done_is_sung() {
        let store = RequestStore::in_memory();
        on_stage(&store);
        store.observe(state(Some(bob()), None, vec![bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
    }

    // ---- kroak-time-pro's `requests` (Q6) ----

    fn status(id: i64, status: HostStatus, act: Option<&str>, title: Option<&str>, secs: Option<i64>) -> RequestStatus {
        RequestStatus {
            source: DEFAULT_SOURCE_ID.into(),
            request_id: id,
            status,
            act: act.map(Into::into),
            artist: title.map(|_| "Candi Staton".into()),
            title: title.map(Into::into),
            sings_in_secs: secs,
            message: None,
        }
    }

    fn with_requests(mut st: KaraokeState, requests: Vec<RequestStatus>) -> KaraokeState {
        st.requests = requests;
        st
    }

    fn tracked_of(store: &RequestStore) -> Tracked {
        store.tracked(1000, |_| true).remove(0)
    }

    const SWAP: &str = "Young Hearts Run Free";

    /// The host swapped the song: the act's next song is the swap, not the
    /// title asked for, so only the id can follow it.
    fn nehanda() -> Singer {
        singer("Nehanda & b", SWAP)
    }

    #[test]
    fn a_swapped_song_is_followed_by_id_from_queued_to_sung() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        let id = r.request_id;

        store.observe(with_requests(state(None, None, vec![], false), vec![status(id, HostStatus::Pending, None, None, None)]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::WithHost);

        let queued = |secs| vec![status(id, HostStatus::Queued, Some("Nehanda & b"), Some(SWAP), secs)];
        store.observe(with_requests(state(Some(bob()), None, vec![bob(), carol(), nehanda()], true), queued(Some(441))));
        let t = tracked_of(&store);
        assert_eq!(t.stage, Stage::Queued);
        assert_eq!(t.sings_in_secs, Some(441));
        assert_eq!(t.queued_title.as_deref(), Some(SWAP));
        assert_eq!(t.queued_artist.as_deref(), Some("Candi Staton"));

        store.observe(with_requests(state(Some(bob()), Some(nehanda()), vec![bob(), nehanda()], true), queued(Some(90))));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);
        // Between songs, with her act up.
        store.observe(with_requests(state(Some(nehanda()), None, vec![nehanda()], false), queued(Some(0))));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);

        let on = vec![status(id, HostStatus::OnStage, Some("Nehanda & b"), Some(SWAP), None)];
        store.observe(with_requests(state(Some(nehanda()), None, vec![nehanda()], true), on));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnNow);
        assert_eq!(store.cancel("dev-a", id).unwrap_err(), CancelError::AlreadySung);

        let sung = vec![status(id, HostStatus::Sung, Some("Nehanda & b"), Some(SWAP), None)];
        store.observe(with_requests(state(Some(bob()), None, vec![bob()], true), sung));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
        // kroak-time-pro restarted (a new session that no longer lists it).
        store.observe(state(Some(bob()), None, vec![bob()], true));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
        assert!(store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1100).is_ok());
    }

    fn carol() -> Singer {
        singer("Carol", "Valerie")
    }

    #[test]
    fn a_song_further_down_the_acts_list_is_queued_not_up_next() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        // Her act is next, but with another song first.
        let next = singer("Nehanda & b", "Bodak Yellow");
        let st = state(Some(bob()), Some(next.clone()), vec![bob(), next], true);
        store.observe(with_requests(st, vec![status(r.request_id, HostStatus::Queued, Some("Nehanda & b"), Some(SWAP), None)]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
    }

    #[test]
    fn a_held_acts_request_is_on_hold() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let st = with_held(state(Some(bob()), None, vec![bob()], true), vec![nehanda()]);
        store.observe(with_requests(st, vec![status(r.request_id, HostStatus::Queued, Some("Nehanda & b"), Some(SWAP), None)]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::OnHold);
    }

    #[test]
    fn the_hosts_wording_shows_while_the_request_waits() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let told = |status_, message: Option<&str>| {
            let mut entry = status(r.request_id, status_, Some("Nehanda & b"), Some(SWAP), None);
            entry.message = message.map(Into::into);
            store.observe(with_requests(state(Some(bob()), None, vec![bob(), nehanda()], true), vec![entry]));
            let t = tracked_of(&store);
            (t.stage, t.note)
        };
        assert_eq!(told(HostStatus::Queued, Some("Sourcing this track")), (Stage::Queued, Some("Sourcing this track".into())));
        assert_eq!(told(HostStatus::Held, Some("Held for the next round")), (Stage::OnHold, Some("Held for the next round".into())));
        // The song is there: nothing left to say.
        assert_eq!(told(HostStatus::Queued, None), (Stage::Queued, None));
        assert_eq!(told(HostStatus::Queued, Some("  ")), (Stage::Queued, None));
        assert!(tracked_of(&store).message.is_none(), "not a message typed in the TUI");
    }

    #[test]
    fn held_and_its_message_are_read() {
        let json = r#"{"source":"kroak-time-ticker","request_id":1,"status":"held","message":"Back soon"}"#;
        let held: RequestStatus = serde_json::from_str(json).unwrap();
        assert_eq!((held.status, held.message.as_deref()), (HostStatus::Held, Some("Back soon")));
    }

    #[test]
    fn deleted_and_dismissed_are_kept_and_free_the_song_again() {
        for (status_, stage) in [(HostStatus::Deleted, Stage::Deleted), (HostStatus::Dismissed, Stage::Dismissed)] {
            let store = RequestStore::in_memory();
            let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
            store.delete(r.request_id);
            store.observe(with_requests(state(None, None, vec![], false), vec![status(r.request_id, status_, None, None, None)]));
            assert_eq!(stage_of(&store, "dev-a"), stage);
            store.observe(state(None, None, vec![], false));
            assert_eq!(stage_of(&store, "dev-a"), stage, "kept once kroak-time-pro stops listing it");
            // Nothing for the host to take out.
            assert!(!store.cancel("dev-a", r.request_id).unwrap().was_taken);
            assert!(store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1100).is_ok());
        }
    }

    #[test]
    fn a_deleted_request_whose_act_comes_back_is_queued_again() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let id = r.request_id;
        store.observe(with_requests(state(None, None, vec![], false), vec![status(id, HostStatus::Deleted, Some("Nehanda & b"), Some(SWAP), None)]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Deleted);
        store.observe(with_requests(state(None, None, vec![nehanda()], false), vec![status(id, HostStatus::Queued, Some("Nehanda & b"), Some(SWAP), Some(300))]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
    }

    #[test]
    fn another_sources_entries_and_unknown_statuses_fall_back_to_matching() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        store.delete(r.request_id);
        let mut other = status(r.request_id, HostStatus::Sung, None, None, None);
        other.source = "wcis-helper".into();
        store.observe(with_requests(state(None, None, vec![alice()], false), vec![other]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued, "matched by name and title");

        let json = r#"{"source":"kroak-time-ticker","request_id":1,"status":"teleported"}"#;
        let unknown: RequestStatus = serde_json::from_str(json).unwrap();
        assert_eq!(unknown.status, HostStatus::Unknown);
        store.observe(with_requests(state(None, None, vec![alice()], false), vec![unknown]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Queued);
    }

    #[test]
    fn the_contracts_source_id_is_used() {
        let store = RequestStore::in_memory();
        store.set_source("my-ticker");
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let mut mine = status(r.request_id, HostStatus::Dismissed, None, None, None);
        mine.source = "my-ticker".into();
        store.observe(with_requests(state(None, None, vec![], false), vec![mine]));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Dismissed);
    }

    #[test]
    fn the_same_title_queued_shows_no_swap() {
        let store = RequestStore::in_memory();
        let r = store.submit_at(new_req("dev-a"), 0, 6 * HOUR, 1000).unwrap();
        let mut st = status(r.request_id, HostStatus::Queued, Some("Alice"), Some("SEX ON FIRE"), None);
        st.artist = Some("Kings Of Leon".into());
        store.observe(with_requests(state(None, None, vec![alice()], false), vec![st]));
        assert!(tracked_of(&store).queued_title.is_none());
    }

    #[test]
    fn kroak_time_pro_state_parses_and_is_not_passed_on() {
        let json = r#"{"current_singer":null,"next_up":null,"rotation":[],"singer_count":0,"is_playing":false,"status":"ok",
            "catalog_serial":3,
            "requests":[{"source":"kroak-time-ticker","request_id":479,"status":"queued","act":"Nehanda & b",
              "artist":"Candi Staton","title":"Young Hearts Run Free 1","sings_in_secs":441,"sings_at":1795901000}]}"#;
        let st: KaraokeState = serde_json::from_str(json).unwrap();
        assert_eq!(st.catalog_serial, Some(3));
        assert_eq!(st.requests[0].status, HostStatus::Queued);
        assert_eq!(st.requests[0].sings_in_secs, Some(441));
        let out = serde_json::to_value(&st).unwrap();
        assert!(out.get("requests").is_none() && out.get("catalog_serial").is_none());
    }

    #[test]
    fn the_same_song_queued_twice_shows_up_next_until_the_second_is_sung() {
        // Known limit: it looks just like a stop.
        let store = RequestStore::in_memory();
        on_stage(&store);
        store.observe(state(Some(bob()), Some(alice()), vec![alice(), bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::UpNext);
        store.observe(state(Some(alice()), None, vec![alice(), bob()], true));
        store.observe(state(Some(bob()), None, vec![bob()], false));
        assert_eq!(stage_of(&store, "dev-a"), Stage::Sung);
    }
}
