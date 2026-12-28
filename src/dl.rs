//! Unduhan: mendukung unduhan bawaan WebView2 dan Unduhan Turbo multi-koneksi ala IDM
//! (WinHTTP Range paralel, work-stealing dinamis, jeda/lanjut lintas sesi, dan progress per segmen).
use super::ui::*;
use super::*;
use crate::idm;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DownloadOperation;

#[derive(Clone, Copy, PartialEq)]
enum State { Run, Queued, Paused, Done, Stopped }

enum PendingStart {
    Turbo {
        cookie: String,
        referer: String,
        target: PathBuf,
        pre_probed: Option<(String, u64, bool)>,
    },
    Ytdlp {
        fmt: idm::YtdlpFmt,
        subs: bool,
    },
}

pub enum DlProbeResult {
    Ready {
        key: u64,
        url: String,
        total: u64,
        path: PathBuf,
        cookie: String,
        referer: String,
    },
    Fallback(u64),
}

pub struct Dl {
    key: u64,
    op: Option<ICoreWebView2DownloadOperation>,
    turbo: Option<idm::Job>,
    ytdlp: Option<idm::YtdlpJob>,
    yt_note: String,
    yt_tag: &'static str,
    yt_subs: bool,
    pending: Option<PendingStart>,
    probing: bool,
    canceled: bool,
    /// Ditulis ke daftar unduhan di disk (tidak untuk jendela privat dan Tab Bara).
    keep: bool,
    path: PathBuf,
    host: String,
    url: String,
    got: i64,
    total: i64,
    state: State,
    why: &'static str,
    err_msg: String,
    conns: u8,
    active_conns: u32,
    segments: Vec<(u64, u64)>,
    can_resume: bool,
    marks: VecDeque<(Instant, i64)>,
    speed: f64,
    /// Waktu aktif mengunduh, tanpa jeda.
    active: Duration,
    last: Instant,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    path: PathBuf,
    host: String,
    size: i64,
    #[serde(default)]
    url: String,
    #[serde(default)]
    total: i64,
    #[serde(default)]
    conns: u8,
    #[serde(default)]
    paused: bool,
}

/// Byte per detik dari jejak (waktu, byte). Saat data berhenti datang, angkanya ikut turun.
fn rate(m: &VecDeque<(Instant, i64)>, now: Instant) -> f64 {
    let (Some(a), Some(b)) = (m.front(), m.back()) else { return 0.0 };
    let quiet = now.duration_since(b.0).as_secs_f64();
    if quiet > 5.0 {
        return 0.0;
    }
    let secs = b.0.duration_since(a.0).as_secs_f64() + (quiet - 1.0).max(0.0);
    if secs < 0.2 { 0.0 } else { (b.1 - a.1) as f64 / secs }
}

pub fn size(b: f64) -> String {
    let (v, u) = match b {
        b if b >= 1e9 => (b / 1073741824.0, "GB"),
        b if b >= 1e6 => (b / 1048576.0, "MB"),
        b => (b / 1024.0, "KB"),
    };
    if u == "KB" || v >= 100.0 { format!("{v:.0} {u}") } else { format!("{v:.1} {u}") }
}

fn left(secs: f64) -> String {
    let t = secs.ceil().max(1.0) as u64;
    match t {
        0..=59 => trf("{} dtk", &[&t]),
        60..=3599 => trf("{} mnt {} dtk", &[&(t / 60), &(t % 60)]),
        _ => trf("{} jam {} mnt", &[&(t / 3600), &(t % 3600 / 60)]),
    }
}

impl Dl {
    fn name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| if self.url.is_empty() { "download".into() } else { idm::filename_from_url(&self.url) })
    }
    fn part(&self) -> f32 {
        if self.state == State::Done { 1.0 } else if self.total > 0 { (self.got as f32 / self.total as f32).clamp(0.0, 1.0) } else { 0.0 }
    }
    fn is_live(&self) -> bool {
        self.op.is_some() || self.turbo.is_some() || self.ytdlp.is_some()
    }
    fn poll(&mut self) {
        let now = Instant::now();
        if let Some(yt) = &self.ytdlp {
            let snap = yt.snapshot();
            if !snap.path.as_os_str().is_empty() && snap.path != self.path && !snap.path.is_dir() {
                self.path = snap.path;
            }
            self.got = snap.got as i64;
            self.total = snap.total as i64;
            self.yt_note = snap.note;
            self.probing = snap.status == idm::Status::Probing;
            if self.state == State::Run {
                self.active += now.duration_since(self.last);
            }
            self.last = now;
            self.state = match snap.status {
                idm::Status::Probing | idm::Status::Running => State::Run,
                idm::Status::Paused => State::Paused,
                idm::Status::Done => State::Done,
                idm::Status::Error(msg) => {
                    self.err_msg = msg;
                    self.why = "";
                    State::Stopped
                }
            };
            self.speed = if self.state == State::Run { snap.speed } else { 0.0 };
            return;
        }
        if let Some(job) = &self.turbo {
            let snap = job.snapshot();
            if !snap.path.as_os_str().is_empty() && snap.path != self.path && !snap.path.is_dir() {
                self.path = snap.path;
            }
            let got = snap.got as i64;
            let total = snap.total as i64;
            if got != self.got || self.marks.is_empty() {
                self.marks.push_back((now, got));
            }
            self.got = got;
            self.total = total;
            self.active_conns = snap.active;
            self.segments = snap.segments;
            self.can_resume = snap.can_resume;
            self.probing = snap.status == idm::Status::Probing;
            while self.marks.len() > 2 && now.duration_since(self.marks[0].0) > Duration::from_secs(3) {
                self.marks.pop_front();
            }
            if self.state == State::Run {
                self.active += now.duration_since(self.last);
            }
            self.last = now;
            let state = match snap.status {
                idm::Status::Probing | idm::Status::Running => State::Run,
                idm::Status::Paused => State::Paused,
                idm::Status::Done => State::Done,
                idm::Status::Error(msg) => {
                    self.err_msg = msg;
                    self.why = "";
                    State::Stopped
                }
            };
            if state != self.state {
                self.marks.clear();
            }
            self.state = state;
            self.speed = if state == State::Run { rate(&self.marks, now) } else { 0.0 };
            return;
        }
        let Some(op) = &self.op else { return };
        let r = engine::dl_read(op);
        if !r.path.as_os_str().is_empty() {
            self.path = r.path;
        }
        if r.got != self.got || self.marks.is_empty() {
            self.marks.push_back((now, r.got));
        }
        self.got = r.got;
        self.total = r.total;
        self.can_resume = engine::dl_can_resume(op);
        while self.marks.len() > 2 && now.duration_since(self.marks[0].0) > Duration::from_secs(3) {
            self.marks.pop_front();
        }
        if self.state == State::Run {
            self.active += now.duration_since(self.last);
        }
        self.last = now;
        let state = match r.end {
            None => State::Run,
            Some(engine::DlEnd::Done) => State::Done,
            Some(engine::DlEnd::Paused) => if self.probing { State::Run } else { State::Paused },
            Some(engine::DlEnd::Stopped(why)) => {
                self.why = why;
                self.err_msg.clear();
                State::Stopped
            }
        };
        if state != self.state {
            self.marks.clear();
        }
        self.state = state;
        self.speed = if state == State::Run && !self.probing { rate(&self.marks, now) } else { 0.0 };
    }
    fn info(&self) -> String {
        if !self.yt_note.is_empty() && self.state == State::Run {
            return tr(&self.yt_note).into();
        }
        if self.probing && self.state == State::Run {
            return tr("Memeriksa server…").into();
        }
        let (got, total, speed) = (size(self.got as f64), size(self.total as f64), size(self.speed));
        match self.state {
            State::Run if self.total > 0 && self.speed > 0.0 => {
                trf("{} dari {}  ·  {}/dtk  ·  sisa {}", &[&got, &total, &speed, &left((self.total - self.got) as f64 / self.speed)])
            }
            State::Run => trf("{}  ·  {}/dtk", &[&got, &speed]),
            State::Queued => tr("Dalam antrean").into(),
            State::Paused => trf("Dijeda  ·  {} dari {}", &[&got, &total]),
            State::Done if self.active.as_secs_f64() > 0.3 => {
                trf("Selesai  ·  {}  ·  rata-rata {}/dtk", &[&got, &size(self.got as f64 / self.active.as_secs_f64())])
            }
            State::Done => trf("Selesai  ·  {}", &[&got]),
            State::Stopped => {
                if !self.err_msg.is_empty() {
                    tr(&self.err_msg).into()
                } else {
                    tr(self.why).into()
                }
            }
        }
    }
}

impl App {
    pub(super) fn load_dls(&mut self) {
        if self.private {
            return;
        }
        for d in load::<Vec<Saved>>(&self.dir, "unduhan.json").unwrap_or_default() {
            if d.paused && !d.url.is_empty() {
                let conns = if d.conns == 0 { 8 } else { d.conns };
                let job = idm::Job::from_saved(d.url.clone(), d.path.clone(), d.total.max(0) as u64, conns);
                let mut dl = Dl {
                    key: 0, op: None, turbo: Some(job), ytdlp: None, yt_note: String::new(), yt_tag: "", yt_subs: false, pending: None, probing: false, canceled: false, keep: true, path: d.path, host: d.host,
                    url: d.url, got: d.size, total: d.total, state: State::Paused, why: "", err_msg: String::new(),
                    conns, active_conns: 0, segments: Vec::new(), can_resume: true,
                    marks: VecDeque::new(), speed: 0.0, active: Duration::ZERO, last: Instant::now(),
                };
                dl.poll();
                self.dls.push(dl);
            } else {
                self.dls.push(Dl {
                    key: 0, op: None, turbo: None, ytdlp: None, yt_note: String::new(), yt_tag: "", yt_subs: false, pending: None, probing: false, canceled: false, keep: true, path: d.path, host: d.host,
                    url: d.url, got: d.size, total: d.size, state: State::Done, why: "", err_msg: String::new(),
                    conns: d.conns, active_conns: 0, segments: Vec::new(), can_resume: false,
                    marks: VecDeque::new(), speed: 0.0, active: Duration::ZERO, last: Instant::now(),
                });
            }
        }
    }

    /// Hentikan `yt-dlp` dan jeda unduhan Turbo dengan aman sebelum browser ditutup.
    pub(super) fn stop_dls_for_exit(&mut self) {
        for d in &mut self.dls {
            if let Some(yt) = d.ytdlp.take() {
                yt.cancel();
            }
            if let Some(job) = &d.turbo {
                if matches!(d.state, State::Run | State::Paused) && !d.canceled {
                    job.pause_and_flush();
                    d.state = State::Paused;
                    d.can_resume = true;
                }
            }
        }
    }

    pub(super) fn save_dls(&mut self) {
        let v: Vec<Saved> = self
            .dls
            .iter()
            .filter(|d| {
                d.keep
                    && (d.state == State::Done
                        || (d.turbo.is_some()
                            && !d.canceled
                            && (d.can_resume || matches!(d.state, State::Run | State::Paused))))
            })
            .map(|d| Saved {
                path: d.path.clone(),
                host: d.host.clone(),
                size: d.got,
                url: if d.state == State::Done { String::new() } else { d.url.clone() },
                total: d.total,
                conns: d.conns,
                paused: d.state != State::Done,
            })
            .collect();
        let v = &v[v.len().saturating_sub(100)..];
        if !self.private {
            Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "unduhan.json", v);
        }
    }

    pub(super) fn dl_new(&mut self, tab: u64, key: u64, op: ICoreWebView2DownloadOperation) {
        let i = self.index(tab);
        let keep = !self.private && i.is_none_or(|i| self.tabs[i].burn.is_none());
        let url = engine::dl_url(&op);
        let mut d = Dl {
            key,
            host: host_of(&url).into(),
            url,
            op: Some(op),
            turbo: None,
            ytdlp: None,
            yt_note: String::new(),
            yt_tag: "",
            yt_subs: false,
            pending: None,
            probing: false,
            canceled: false,
            keep,
            path: PathBuf::new(),
            got: 0,
            total: 0,
            state: State::Run,
            why: "",
            err_msg: String::new(),
            conns: 0,
            active_conns: 0,
            segments: Vec::new(),
            can_resume: false,
            marks: VecDeque::new(),
            speed: 0.0,
            active: Duration::ZERO,
            last: Instant::now(),
        };
        d.poll();
        self.dls.push(d);
    }

    /// Jalankan probe Range HTTP di thread latar; hasilnya dikirim lewat channel `WM_DL`.
    pub(super) fn dl_probe(&mut self, key: u64, url: String, path: PathBuf, cookie: String, referer: String) {
        if let Some(d) = self.dls.iter_mut().find(|d| d.key == key) {
            d.probing = true;
        }
        let (tx, hwnd) = (self.dl_tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let msg = match idm::probe_range(&url, &cookie, &referer, 4_500) {
                Ok(pr) if pr.range_ok && pr.total >= idm::MIN_MULTI_BYTES => DlProbeResult::Ready {
                    key,
                    url: pr.final_url,
                    total: pr.total,
                    path,
                    cookie,
                    referer,
                },
                _ => DlProbeResult::Fallback(key),
            };
            let _ = tx.send(msg);
            let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_DL, WPARAM(0), LPARAM(0)) };
        });
    }

    pub(super) fn dl_probe_msg(&mut self) {
        let conns = self.set.dl_conns.max(4);
        let max_act = self.set.dl_max_active;
        while let Ok(msg) = self.dl_rx.try_recv() {
            match msg {
                DlProbeResult::Ready { key, url, total, path, cookie, referer } => {
                    let other_running = self.dls.iter().filter(|d| d.key != key && d.state == State::Run).count();
                    let queue_it = max_act > 0 && other_running >= max_act as usize;
                    if let Some(d) = self.dls.iter_mut().find(|d| d.key == key) {
                        d.probing = false;
                        // Jika pengguna sudah membatalkan selama probe, jangan mulai Turbo.
                        if d.canceled || d.state == State::Stopped {
                            continue;
                        }
                        if let Some(op) = d.op.take() {
                            let _ = unsafe { op.Cancel() };
                        }
                        let target = if path.as_os_str().is_empty() {
                            crate::shell::downloads_dir()
                        } else {
                            path
                        };
                        d.url = url.clone();
                        d.host = host_of(&d.url).into();
                        d.total = total as i64;
                        d.got = 0;
                        d.conns = conns;
                        d.marks.clear();
                        d.last = Instant::now();
                        if queue_it {
                            d.pending = Some(PendingStart::Turbo {
                                cookie,
                                referer,
                                target,
                                pre_probed: Some((url, total, true)),
                            });
                            d.state = State::Queued;
                        } else {
                            let job = idm::Job::start(url.clone(), target, conns, cookie, referer, Some((url, total, true)));
                            d.turbo = Some(job);
                            d.state = State::Run;
                            d.poll();
                        }
                    }
                }
                DlProbeResult::Fallback(key) => {
                    if let Some(d) = self.dls.iter_mut().find(|d| d.key == key) {
                        d.probing = false;
                        if d.canceled || d.state == State::Stopped {
                            continue;
                        }
                        if let Some(op) = &d.op {
                            let _ = unsafe { op.Resume() };
                        }
                        d.marks.clear();
                        d.poll();
                    }
                }
            }
        }
    }

    /// Mulai unduhan Turbo baru dari URL manual (+ Tambah URL, klik kanan tautan, atau Deteksi Media).
    pub(super) fn dl_add_url(&mut self, url: String, cookie: String, referer: String, suggested: Option<String>) {
        let u = url.trim().to_string();
        if !u.starts_with("http://") && !u.starts_with("https://") {
            self.modals.push(Modal::Msg(tr("Alamat unduhan harus diawali http:// atau https://").into()));
            return;
        }
        if suggested.is_none() && cookie.is_empty() && idm::is_ytdlp_page(&u).is_some() {
            self.dl_ytdlp(u, String::new(), idm::YtdlpFmt::BestMp4);
            return;
        }
        let conns = if self.set.dl_conns > 1 { self.set.dl_conns } else { 8 };
        let dir = crate::shell::downloads_dir();
        let _ = std::fs::create_dir_all(&dir);
        let target = match suggested.filter(|s| !s.trim().is_empty()) {
            Some(name) => idm::unique_path(&dir, &name),
            None => dir,
        };
        let init_path = if target.is_dir() { PathBuf::new() } else { target.clone() };
        let queue_it = self.dl_queue_full();
        let (turbo, pending, state, probing) = if queue_it {
            (None, Some(PendingStart::Turbo { cookie, referer, target, pre_probed: None }), State::Queued, false)
        } else {
            (Some(idm::Job::start(u.clone(), target, conns, cookie, referer, None)), None, State::Run, true)
        };
        let mut d = Dl {
            key: 0,
            op: None,
            turbo,
            ytdlp: None,
            yt_note: String::new(),
            yt_tag: "",
            yt_subs: false,
            pending,
            probing,
            canceled: false,
            keep: !self.private,
            path: init_path,
            host: host_of(&u).into(),
            url: u,
            got: 0,
            total: 0,
            state,
            why: "",
            err_msg: String::new(),
            conns,
            active_conns: 0,
            segments: Vec::new(),
            can_resume: false,
            marks: VecDeque::new(),
            speed: 0.0,
            active: Duration::ZERO,
            last: Instant::now(),
        };
        d.poll();
        self.dls.push(d);
        self.open_page(Page::Downloads);
    }

    /// Mulai unduhan media YouTube / media sosial via `yt-dlp` langsung masuk ke halaman Unduhan.
    pub(super) fn dl_ytdlp(&mut self, url: String, title: String, fmt: idm::YtdlpFmt) {
        let u = url.trim().to_string();
        if !u.starts_with("http://") && !u.starts_with("https://") {
            return;
        }
        let subs = self.set.dl_yt_subs && matches!(fmt, idm::YtdlpFmt::BestMp4 | idm::YtdlpFmt::Mp4720 | idm::YtdlpFmt::Mp4480);
        let clean_title = idm::sanitize_filename(title.trim_end_matches(" - YouTube").trim());
        let fname = if clean_title.is_empty() {
            format!("media.{}", fmt.ext())
        } else {
            format!("{clean_title}.{}", fmt.ext())
        };
        let out_dir = crate::shell::downloads_dir();
        let init_path = out_dir.join(&fname);
        let queue_it = self.dl_queue_full();
        let (ytdlp, pending, state, probing, yt_note) = if queue_it {
            (None, Some(PendingStart::Ytdlp { fmt, subs }), State::Queued, false, String::new())
        } else {
            let job = idm::YtdlpJob::start(u.clone(), fmt, subs, self.dir.clone(), out_dir, init_path.clone());
            (Some(job), None, State::Run, true, "Menyiapkan yt-dlp…".into())
        };
        let mut d = Dl {
            key: 0,
            op: None,
            turbo: None,
            ytdlp,
            yt_note,
            yt_tag: fmt.tag(),
            yt_subs: subs,
            pending,
            probing,
            canceled: false,
            keep: !self.private,
            path: init_path,
            host: host_of(&u).into(),
            url: u,
            got: 0,
            total: 0,
            state,
            why: "",
            err_msg: String::new(),
            conns: 0,
            active_conns: 0,
            segments: Vec::new(),
            can_resume: false,
            marks: VecDeque::new(),
            speed: 0.0,
            active: Duration::ZERO,
            last: Instant::now(),
        };
        d.poll();
        self.dls.push(d);
        self.open_page(Page::Downloads);
    }

    fn dl_active_count(&self) -> usize {
        self.dls.iter().filter(|d| d.state == State::Run).count()
    }

    fn dl_queue_full(&self) -> bool {
        self.set.dl_max_active > 0 && self.dl_active_count() >= self.set.dl_max_active as usize
    }

    fn dl_start_queued(&mut self, i: usize) {
        let dir = self.dir.clone();
        let Some(d) = self.dls.get_mut(i) else { return };
        let Some(p) = d.pending.take() else { return };
        match p {
            PendingStart::Turbo { cookie, referer, target, pre_probed } => {
                let conns = d.conns.max(4);
                let is_probing = pre_probed.is_none();
                let job = idm::Job::start(d.url.clone(), target, conns, cookie, referer, pre_probed);
                d.turbo = Some(job);
                d.state = State::Run;
                d.probing = is_probing;
                d.marks.clear();
                d.last = Instant::now();
                d.poll();
            }
            PendingStart::Ytdlp { fmt, subs } => {
                let out_dir = crate::shell::downloads_dir();
                let job = idm::YtdlpJob::start(d.url.clone(), fmt, subs, dir, out_dir, d.path.clone());
                d.ytdlp = Some(job);
                d.yt_note = "Menyiapkan yt-dlp…".into();
                d.state = State::Run;
                d.probing = true;
                d.last = Instant::now();
                d.poll();
            }
        }
    }

    fn dl_pump_queue(&mut self) {
        while !self.dl_queue_full() {
            let Some(idx) = self.dls.iter().position(|d| d.state == State::Queued && d.pending.is_some()) else {
                break;
            };
            self.dl_start_queued(idx);
        }
    }

    pub(super) fn cycle_dl_queue(&mut self) {
        self.set.dl_max_active = match self.set.dl_max_active {
            0 => 1,
            1 => 2,
            2 => 3,
            3 => 4,
            _ => 0,
        };
        self.save_settings();
        self.dl_pump_queue();
    }

    pub(super) fn toggle_dl_auto_sort(&mut self) {
        self.set.dl_auto_sort = !self.set.dl_auto_sort;
        self.save_settings();
    }

    pub(super) fn cycle_dl_turbo(&mut self) {
        self.set.dl_conns = match self.set.dl_conns {
            0 => 4,
            1..=4 => 8,
            5..=8 => 16,
            _ => 0,
        };
        engine::DL_CONNS.set(self.set.dl_conns);
        self.save_settings();
    }

    pub(super) fn cycle_dl_limit(&mut self) {
        self.set.dl_limit_kb = match self.set.dl_limit_kb {
            0 => 1024,
            1..=1024 => 5120,
            1025..=5120 => 10240,
            _ => 0,
        };
        idm::set_speed_limit_kb(self.set.dl_limit_kb);
        self.save_settings();
    }

    pub(super) fn dl_running(&self) -> bool {
        self.dls.iter().any(|d| d.state == State::Run || d.state == State::Queued || d.probing)
    }

    /// Perbarui semua unduhan yang belum selesai, rapikan folder bila aktif, lalu jalankan antrean berikutnya.
    pub(super) fn dl_poll(&mut self) {
        let auto_sort = self.set.dl_auto_sort;
        let dl_root = if auto_sort { Some(crate::shell::downloads_dir()) } else { None };
        let mut dirty = false;
        for d in self.dls.iter_mut().filter(|d| d.is_live()) {
            let prev = d.state;
            d.poll();
            if d.state == State::Done {
                d.op = None;
                d.turbo = None;
                d.ytdlp = None;
                d.pending = None;
                d.yt_note.clear();
                d.segments.clear();
                if let Some(root) = &dl_root {
                    if let Some(moved) = idm::auto_sort_file(&d.path, root) {
                        d.path = moved;
                    }
                }
                dirty = true;
            } else if d.state == State::Stopped && d.ytdlp.is_some() {
                d.ytdlp = None;
                d.yt_note.clear();
            } else if prev != d.state && d.turbo.is_some() {
                dirty = true;
            }
        }
        self.dl_pump_queue();
        if dirty {
            self.save_dls();
        }
    }

    pub(super) fn open_download(&self, i: usize) {
        let Some(d) = self.dls.get(i) else { return };
        unsafe {
            windows::Win32::UI::Shell::ShellExecuteW(Some(self.hwnd), w!("open"), &HSTRING::from(d.path.as_path()), None, None, SW_SHOWNORMAL);
        }
    }

    pub(super) fn dl_act(&mut self, i: usize, what: u8) {
        let Some(d) = self.dls.get_mut(i) else { return };
        match what {
            0 | 3 if !d.path.exists() => self.modals.push(Modal::Msg(tr("Berkasnya sudah tidak ada di folder unduhan.").into())),
            0 if d.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("crx")) => {
                let p = d.path.clone();
                self.ext_event(ExtEv::InstallCrxFile(p));
            }
            0 if is_risky_download(&d.path) => {
                self.modals.push(Modal::ConfirmOpenDl(i));
            }
            0 => self.open_download(i),
            1 => {
                if d.state == State::Queued && d.pending.is_some() {
                    self.dl_start_queued(i);
                    self.dl_poll();
                    return;
                }
                if let Some(job) = &d.turbo {
                    if d.state == State::Run {
                        job.pause();
                    } else {
                        job.resume();
                    }
                    d.marks.clear();
                } else if let Some(op) = &d.op {
                    let _ = unsafe { if d.state == State::Run { op.Pause() } else { op.Resume() } };
                    d.marks.clear();
                }
            }
            2 => {
                d.canceled = true;
                if d.state == State::Queued {
                    d.pending = None;
                    d.state = State::Stopped;
                    d.err_msg = "Dibatalkan".into();
                } else if let Some(yt) = &d.ytdlp {
                    yt.cancel();
                } else if let Some(job) = &d.turbo {
                    job.cancel();
                } else if let Some(op) = &d.op {
                    let _ = unsafe { op.Cancel() };
                }
            }
            3 => {
                let p = HSTRING::from(d.path.as_path());
                unsafe {
                    let pidl = windows::Win32::UI::Shell::ILCreateFromPathW(&p);
                    if !pidl.is_null() {
                        let _ = windows::Win32::UI::Shell::SHOpenFolderAndSelectItems(pidl, None, 0);
                        windows::Win32::UI::Shell::ILFree(Some(pidl));
                    }
                }
            }
            // Berkas yang ditahan pemeriksaan keamanan diputuskan di panel bawaan mesin.
            5 => {
                if let Some(v) = self.tabs.iter().find_map(|t| t.view.as_ref()) {
                    v.downloads();
                }
            }
            4 => {
                if let Some(yt) = &d.ytdlp {
                    yt.cancel();
                }
                if let Some(job) = &d.turbo {
                    job.cancel();
                }
                self.dls.remove(i);
                self.save_dls();
            }
            6 if d.turbo.is_some() && !d.canceled && matches!(d.state, State::Paused | State::Stopped) => {
                self.modals.push(Modal::RefreshDl(i));
            }
            _ => {}
        }
        self.dl_poll();
    }

    /// Ganti tautan unduhan yang dijeda/gagal lalu lanjutkan dari progres `.part` tanpa mengulang dari 0%.
    pub(super) fn dl_refresh_url(&mut self, i: usize, new_url: String) {
        let u = new_url.trim().to_string();
        let Some(d) = self.dls.get_mut(i) else { return };
        let Some(job) = &d.turbo else { return };
        match job.refresh_url(u.clone()) {
            Ok(()) => {
                d.url = u.clone();
                d.host = host_of(&u).into();
                d.err_msg.clear();
                d.why = "";
                d.marks.clear();
                d.state = State::Run;
                d.probing = true;
                self.save_dls();
                self.dl_poll();
            }
            Err(msg) => {
                self.modals.push(Modal::Msg(tr(msg).into()));
            }
        }
    }

    /// Lebar pil unduhan di toolbar; 0 bila tidak ada unduhan pada sesi ini.
    pub(super) fn dl_pill_w(&self, w: i32) -> i32 {
        let show = self.dls.iter().any(|d| d.is_live() || d.active > Duration::ZERO);
        if show && w > self.s(700) { self.s(154) } else { 0 }
    }

    pub(super) fn paint_dl_pill(&mut self, c: &Canvas, r: RECT) {
        let k = self.col();
        let s = |v: i32| self.s(v);
        let g = self.glow(Hit::Downloads);
        let rim = if g > 0.0 { op(lerp(k.hover, self.ac(), g * 0.6)) } else { k.border };
        c.glass_card(&r, s(15), op(lerp(k.field, k.hover, g * 0.7)), rim);
        let run: Vec<&Dl> = self.dls.iter().filter(|d| d.state == State::Run).collect();
        let (got, total) = run.iter().fold((0i64, 0i64), |a, d| (a.0 + d.got, a.1 + d.total.max(d.got)));
        let part = if run.is_empty() { 1.0 } else { got as f32 / total.max(1) as f32 };
        let d = rect(r.left + s(6), r.top + s(5), s(20), s(20));
        c.arc(&d, s(2), op(k.hover), 0.0, 360.0);
        c.arc(&d, s(2), op(self.ac()), -90.0, (360.0 * part).max(6.0));
        c.text("\u{E896}", &d, &self.fonts.tiny, self.ac(), CENTER);
        let text = if run.is_empty() {
            let d = self.dls.iter().rev().find(|d| d.is_live() || d.active > Duration::ZERO);
            tr(match d.map(|d| d.state) { Some(State::Paused) => "Dijeda", Some(State::Stopped) => "Unduhan", _ => "Selesai" }).to_string()
        } else {
            format!("{:.0}%  ·  {}/s", part * 100.0, size(run.iter().map(|d| d.speed).sum()))
        };
        c.text(&text, &RECT { left: r.left + s(33), right: r.right - s(4), ..r }, &self.fonts.small, k.text, LEFT);
        self.hits.push((r, Hit::Downloads));
    }

    pub(super) fn paint_downloads(&mut self, buf: &Surface) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let area = self.content;
        let (ga, gb) = self.grad();
        c.fill(&area, k.page);
        let w = s(860).min(area.right - s(40));
        let x = (area.right - w) / 2;
        let rh = s(104);
        let filter_h = if self.list_filter_visible() { s(54) } else { 0 };
        let q = self.list_filter.trim().to_lowercase();
        let shown: Vec<usize> = (0..self.dls.len())
            .rev()
            .filter(|&i| {
                if q.is_empty() {
                    return true;
                }
                let d = &self.dls[i];
                d.name().to_lowercase().contains(&q)
                    || d.host.to_lowercase().contains(&q)
                    || d.url.to_lowercase().contains(&q)
            })
            .collect();
        let n = shown.len();
        self.scroll_max = (filter_h + s(204) + n as i32 * rh - (area.bottom - area.top)).max(0);
        let y0 = area.top + filter_h + s(20) - self.scroll;
        let run = self.dls.iter().filter(|d| d.state == State::Run).count();
        let queued = self.dls.iter().filter(|d| d.state == State::Queued).count();
        let sub = if run > 0 && queued > 0 {
            trf("{} berjalan · {} antre · {}/dtk", &[&run, &queued, &size(self.dls.iter().map(|d| d.speed).sum())])
        } else if run > 0 {
            trf("{} berjalan  ·  {}/dtk", &[&run, &size(self.dls.iter().map(|d| d.speed).sum())])
        } else {
            trf("{} berkas", &[&n])
        };
        let hero = rect(x, y0, w, s(104));
        self.hero(&c, hero, tr("Unduhan"), &sub, "\u{E896}");
        // Tombol Tambah URL di pita judul.
        let add_w = c.text_width(tr("Tambah URL"), &self.fonts.semi) + s(54);
        self.pill(&c, rect(hero.right - s(156) - add_w, y0 + s(33), add_w, s(38)), "\u{E710}", "Tambah URL", Hit::AddDl, true);

        // Baris kontrol Unduhan IDM v2: Turbo, Batas kecepatan, Antrean, dan Perapi folder otomatis.
        let bar_y = y0 + s(114);
        let mut bx = x;
        let t_lbl = if self.set.dl_conns > 1 {
            trf("Turbo: {} koneksi", &[&self.set.dl_conns])
        } else {
            tr("Turbo: Mati").to_string()
        };
        let l_lbl = if self.set.dl_limit_kb > 0 {
            trf("Batas: {} MB/s", &[&(self.set.dl_limit_kb / 1024).max(1)])
        } else {
            tr("Batas: Mati").to_string()
        };
        let q_lbl = if self.set.dl_max_active > 0 {
            trf("Antrean: Maks {}", &[&self.set.dl_max_active])
        } else {
            tr("Antrean: Tanpa batas").to_string()
        };
        let s_lbl = if self.set.dl_auto_sort {
            tr("Rapikan folder: Aktif").to_string()
        } else {
            tr("Rapikan folder: Mati").to_string()
        };
        for (glyph, lbl, active_on, hit) in [
            ("\u{E945}", t_lbl, self.set.dl_conns > 1, Hit::DlTurbo),
            ("\u{EC4A}", l_lbl, self.set.dl_limit_kb > 0, Hit::DlLimit),
            ("\u{E8FD}", q_lbl, self.set.dl_max_active > 0, Hit::DlQueue),
            ("\u{E8B7}", s_lbl, self.set.dl_auto_sort, Hit::DlSort),
        ] {
            let pw = c.text_width(&lbl, &self.fonts.semi) + s(44);
            if bx + pw > x + w {
                break;
            }
            let pr = rect(bx, bar_y, pw, s(34));
            let g = self.glow(hit);
            c.round(&pr, s(17), op(lerp(k.field, self.ac(), if active_on { 0.14 + g * 0.25 } else { g * 0.25 })));
            c.text(glyph, &rect(pr.left + s(10), pr.top, s(18), s(34)), &self.fonts.icon, if active_on { self.ac() } else { k.dim }, CENTER);
            c.text(&lbl, &RECT { left: pr.left + s(32), top: pr.top, right: pr.right - s(10), bottom: pr.bottom }, &self.fonts.semi, k.text, LEFT);
            self.hits.push((pr, hit));
            bx += pw + s(8);
        }

        let y1 = y0 + s(160);
        if n == 0 {
            let msg = if self.dls.is_empty() { tr("Belum ada unduhan") } else { tr("Tidak ada hasil yang cocok") };
            self.empty(&c, rect(x, y1, w, s(160)), "\u{E896}", msg);
        }
        for (at, &i) in shown.iter().enumerate() {
            let r = rect(x, y1 + at as i32 * rh, w, rh - s(10));
            if r.top > area.bottom {
                break;
            }
            if r.bottom < area.top + filter_h {
                continue;
            }
            self.card(&c, &r, 0.0);
            let d = &self.dls[i];
            let (state, part, name, host, info, why, resumable, has_turbo, canceled, segs, conns, active_conns, is_yt, yt_tag, yt_subs) = (
                d.state,
                d.part(),
                d.name(),
                d.host.clone(),
                d.info(),
                d.why,
                d.can_resume,
                d.turbo.is_some(),
                d.canceled,
                d.segments.clone(),
                d.conns,
                d.active_conns,
                d.ytdlp.is_some(),
                d.yt_tag,
                d.yt_subs,
            );
            // tombol, dari kanan ke kiri
            let mut acts: Vec<(&str, &str, u8, bool)> = match state {
                State::Run if is_yt => vec![("\u{E711}", "Batal", 2, false)],
                State::Run => vec![("\u{E711}", "Batal", 2, false), ("\u{E769}", "Jeda", 1, false)],
                State::Queued => vec![("\u{E711}", "Batal", 2, false), ("\u{E768}", "Mulai sekarang", 1, true)],
                State::Paused => vec![("\u{E711}", "Batal", 2, false), ("\u{E768}", "Lanjut", 1, true)],
                State::Done => vec![("\u{E8BB}", "", 4, false), ("\u{E8B7}", "Folder", 3, false), ("\u{E8A7}", "Buka", 0, true)],
                State::Stopped => vec![("\u{E8BB}", "", 4, false)],
            };
            if state == State::Stopped && why == engine::DL_HELD {
                acts.push(("\u{EA18}", "Tinjau", 5, true));
            } else if state == State::Stopped && resumable {
                acts.push(("\u{E768}", "Lanjut", 1, true));
            }
            if has_turbo && !canceled && matches!(state, State::Paused | State::Stopped) && why != engine::DL_HELD {
                acts.push(("\u{E72C}", "Ganti tautan", 6, false));
            }
            let mut end = r.right - s(16);
            for (g, label, what, main) in acts {
                let hit = Hit::Dl(i, what);
                if label.is_empty() {
                    self.button(&c, rect(end - s(32), r.top + s(16), s(32), s(32)), g, hit, true, Some(k.dim));
                    end -= s(38);
                } else {
                    let bw = c.text_width(tr(label), &self.fonts.semi) + s(56);
                    self.pill(&c, rect(end - bw, r.top + s(15), bw, s(34)), g, label, hit, main);
                    end -= bw + s(8);
                }
            }
            // lingkaran persentase
            let ring = rect(r.left + s(16), r.top + s(20), s(52), s(52));
            c.arc(&ring, s(5), op(k.hover), 0.0, 360.0);
            let color = if state == State::Stopped { 0xe0263c } else { self.ac() };
            if part > 0.0 {
                c.arc(&ring, s(5), op(color), -90.0, (360.0 * part).max(4.0));
            }
            match state {
                State::Done => c.text("\u{E73E}", &ring, &self.fonts.icon, color, CENTER),
                State::Queued => c.text("\u{E823}", &ring, &self.fonts.icon, k.dim, CENTER),
                State::Stopped => c.text("\u{E7BA}", &ring, &self.fonts.icon, color, CENTER),
                _ => c.text(&format!("{:.0}%", part * 100.0), &ring, &self.fonts.semi, k.text, CENTER),
            }
            let l = r.left + s(84);
            c.text(&name, &RECT { left: l, top: r.top + s(12), right: end - s(8), bottom: r.top + s(34) }, &self.fonts.bold, k.text, LEFT);
            // Host + lencana Turbo multi-koneksi ala IDM
            let mut host_x = l;
            if conns > 1 {
                let shown_c = if state == State::Run && active_conns > 0 { active_conns } else { conns as u32 };
                let bt = trf("Turbo · {} koneksi", &[&shown_c]);
                let bw = c.text_width(&bt, &self.fonts.small) + s(14);
                let br = rect(host_x, r.top + s(33), bw, s(18));
                c.round(&br, s(9), op(lerp(k.field, self.ac(), if self.dark { 0.24 } else { 0.14 })));
                c.text(&bt, &br, &self.fonts.small, self.ac(), CENTER);
                host_x = br.right + s(8);
            } else if !yt_tag.is_empty() {
                let bt = if yt_subs {
                    format!("yt-dlp · {yt_tag} · SUB")
                } else {
                    format!("yt-dlp · {yt_tag}")
                };
                let bw = c.text_width(&bt, &self.fonts.small) + s(14);
                let br = rect(host_x, r.top + s(33), bw, s(18));
                c.round(&br, s(9), op(lerp(k.field, self.ac(), if self.dark { 0.24 } else { 0.14 })));
                c.text(&bt, &br, &self.fonts.small, self.ac(), CENTER);
                host_x = br.right + s(8);
            }
            c.text(&host, &RECT { left: host_x, top: r.top + s(33), right: end - s(8), bottom: r.top + s(52) }, &self.fonts.small, k.dim, LEFT);
            c.text(&info, &RECT { left: l, top: r.top + s(54), right: r.right - s(90), bottom: r.top + s(73) }, &self.fonts.small, k.text, LEFT);
            if matches!(state, State::Run | State::Paused) {
                let bar = rect(l, r.bottom - s(14), r.right - s(18) - l, s(6));
                if segs.len() > 1 {
                    // Bilah progres multi-segmen ala IDM: setiap bagian terisi paralel secara langsung.
                    let gap = s(2);
                    let total_w = (bar.right - bar.left - gap * (segs.len() as i32 - 1)).max(segs.len() as i32);
                    let seg_w = (total_w / segs.len() as i32).max(s(4));
                    for (si, &(done, len)) in segs.iter().enumerate() {
                        let sx = bar.left + si as i32 * (seg_w + gap);
                        let sw = if si + 1 == segs.len() { (bar.right - sx).max(s(4)) } else { seg_w };
                        let sr = rect(sx, bar.top, sw, bar.bottom - bar.top);
                        c.round(&sr, s(2), op(k.hover));
                        let frac = if len > 0 { (done as f32 / len as f32).clamp(0.0, 1.0) } else { 0.0 };
                        let fw = (sw as f32 * frac) as i32;
                        if fw > 0 {
                            c.round2(&rect(sr.left, sr.top, fw.max(s(3)).min(sw), sr.bottom - sr.top), s(2), ga, gb);
                        }
                    }
                } else {
                    c.round(&bar, s(3), op(k.hover));
                    let fill = ((bar.right - bar.left) as f32 * part) as i32;
                    if fill > 0 {
                        c.round2(&RECT { right: bar.left + fill.max(s(5)), ..bar }, s(3), ga, gb);
                    }
                }
                let pct = format!("{:.1}%", part * 100.0);
                c.text(&pct, &RECT { left: r.right - s(90), top: r.top + s(54), right: r.right - s(18), bottom: r.top + s(73) }, &self.fonts.semi, k.text, RIGHT);
            }
        }
        // Bilah pencarian cepat Unduhan tetap di puncak halaman.
        if self.list_filter_visible() {
            c.fill(&rect(area.left, area.top, area.right - area.left, filter_h + s(4)), k.page);
            let fbox = rect(x, area.top + s(10), w, s(38));
            c.round(&fbox, s(13), op(k.field));
            c.text("\u{E721}", &rect(fbox.left + s(10), fbox.top, s(24), s(38)), &self.fonts.icon, k.dim, CENTER);
            self.hits.push((fbox, Hit::FindBox));
            if !self.list_filter.is_empty() {
                self.button(&c, rect(fbox.right - s(34), fbox.top + s(4), s(30), s(30)), "\u{E711}", Hit::FindClose, true, Some(k.dim));
            }
        }
    }
}

fn is_risky_download(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "exe" | "msi" | "bat" | "cmd" | "com" | "scr" | "ps1" | "vbs" | "js" | "jse" | "wsf" | "wsh" | "msc" | "cpl"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kecepatan_asli() {
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        // 2 MB per detik, dicatat tiap 500 ms
        let m: VecDeque<_> = (0..=6).map(|i| (at(i * 500), i as i64 * 1_000_000)).collect();
        assert_eq!(rate(&m, at(3000)).round(), 2_000_000.0);
        assert_eq!(rate(&m, at(3400)).round(), 2_000_000.0);
        assert!(rate(&m, at(6000)) < 1_300_000.0);
        assert_eq!(rate(&m, at(9000)), 0.0);
        assert_eq!(rate(&VecDeque::from([(t, 0)]), t), 0.0);
    }

    #[test]
    fn tulisan_ukuran() {
        assert_eq!(size(512.0 * 1024.0), "512 KB");
        assert_eq!(size(12.34 * 1048576.0), "12.3 MB");
        assert_eq!(size(2.5 * 1073741824.0), "2.5 GB");
        assert_eq!(left(75.0), "1 min 15 s");
        assert_eq!(left(3700.0), "1 h 1 min");
    }
}
