//! Ekstensi di aplikasi: daftar, detail, pembaruan transparan, mode pengembang, .crx lokal, toolbar, dan jendela kecil.
use super::ui::*;
use super::*;
use crate::crx::{self, Info};
use crate::engine::POP_ID;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, serde::Serialize, serde::Deserialize)]
pub(super) enum Source {
    #[default]
    Store,
    Folder,
    File,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Saved {
    id: String,
    on: bool,
    /// Sudah dihapus pengguna, tetapi mesin web belum sempat melepasnya.
    #[serde(default)]
    gone: bool,
    /// Ikonnya tampil di toolbar atas. Ekstensi lama (tanpa field ini) ikut tampil.
    #[serde(default = "yes")]
    pin: bool,
    #[serde(default)]
    source: Source,
    /// Folder asal untuk mode pengembang (Folder).
    #[serde(default)]
    path: Option<PathBuf>,
    /// Nama subfolder internal di bawah `ekstensi/` bila berbeda dari `id` (mis. `dev-<hash>`).
    #[serde(default)]
    dir: Option<String>,
}

pub struct Ext {
    pub(super) id: String,
    pub(super) on: bool,
    pub(super) gone: bool,
    pub(super) pin: bool,
    pub(super) source: Source,
    pub(super) origin: Option<PathBuf>,
    pub(super) slot: Option<String>,
    pub(super) info: Info,
    /// Pembaruan yang menunggu persetujuan izin baru: (info versi baru, daftar izin tambahan).
    pub(super) pending: Option<(Info, Vec<String>)>,
    icon: Option<Image>,
}

impl Ext {
    fn folder(&self, data_dir: &Path) -> PathBuf {
        if let Some(slot) = self.slot.as_deref().filter(|s| crx::is_safe_slot(s) && store::wall_file(data_dir, s).is_some()) {
            crx::folder(data_dir, slot)
        } else {
            crx::folder(data_dir, &self.id)
        }
    }

    fn slot_key(&self) -> &str {
        self.slot.as_deref().unwrap_or(&self.id)
    }
}

/// Jendela kecil milik tombol ekstensi.
pub struct ExtPop {
    hwnd: HWND,
    url: String,
    view: Option<View>,
    right: i32,
    top: i32,
}

impl Drop for ExtPop {
    fn drop(&mut self) {
        self.view = None;
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

pub(super) const SWITCH: u8 = 1;
pub(super) const REMOVE: u8 = 2;
pub(super) const INSTALL: u8 = 3;
pub(super) const SHOP: u8 = 4;
pub(super) const PUZZLE: u8 = 5;
pub(super) const OPTIONS: u8 = 6;
/// Klik ikon ekstensi di toolbar: buka jendela kecilnya.
pub(super) const OPEN: u8 = 7;
/// Sematkan / lepas ikon ekstensi dari toolbar.
pub(super) const PIN: u8 = 8;
/// E1: periksa pembaruan, setujui, tolak.
pub(super) const CHECK: u8 = 9;
pub(super) const APPROVE: u8 = 10;
pub(super) const REJECT: u8 = 11;
/// E2: toggle mode pengembang, muat folder, muat ulang.
pub(super) const DEV_MODE: u8 = 12;
pub(super) const LOAD_FOLDER: u8 = 13;
pub(super) const RELOAD: u8 = 14;
/// E3: pasang berkas .crx lokal.
pub(super) const LOAD_CRX: u8 = 15;
/// E4: buka detail, kembali ke daftar, buka folder di Explorer.
pub(super) const DETAIL: u8 = 16;
pub(super) const BACK: u8 = 17;
pub(super) const SHOW_DIR: u8 = 18;

impl App {
    pub(super) fn load_exts(&mut self) {
        if self.private {
            return;
        }
        let list: Vec<Saved> = load(&self.dir, "ekstensi.json").unwrap_or_default();
        for s in list {
            if !crx::is_safe_slot(&s.id) {
                continue;
            }
            let slot_name = s.dir.as_deref().filter(|n| crx::is_safe_slot(n) && store::wall_file(&self.dir, n).is_some()).unwrap_or(&s.id);
            let mut pending = None;
            // Pembaruan yang sudah diunduh dipasang di sini selagi mesin web belum menyala,
            // kecuali bila meminta izin baru (menunggu persetujuan pengguna).
            if !s.gone && s.source == Source::Store {
                let pend_dir = crx::pending_folder(&self.dir, &s.id);
                if pend_dir.join("manifest.json").is_file() {
                    let cur = crx::read(&crx::folder(&self.dir, slot_name)).ok();
                    let next = crx::read(&pend_dir).ok();
                    match (cur, next) {
                        (Some(old), Some(new)) if crx::has_extra_wants(&old, &new) => {
                            let added = crx::extra_access(&old, &new);
                            pending = Some((new, added));
                        }
                        (Some(_), Some(_)) => {
                            let _ = crx::swap(&self.dir, &s.id);
                        }
                        (None, Some(new)) => {
                            let added = new.access.clone();
                            pending = Some((new, added));
                        }
                        (_, None) => crx::discard(&self.dir, &s.id),
                    }
                }
            }
            let info = crx::read(&crx::folder(&self.dir, slot_name));
            let gone = s.gone || info.is_err();
            self.push_ext(s.id, s.on, gone, s.pin, s.source, s.path, s.dir, info.unwrap_or_default(), pending);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_ext(
        &mut self,
        id: String,
        on: bool,
        gone: bool,
        pin: bool,
        source: Source,
        origin: Option<PathBuf>,
        slot: Option<String>,
        info: Info,
        pending: Option<(Info, Vec<String>)>,
    ) {
        let icon = info.icon.as_deref().and_then(Image::from_file);
        self.exts.retain(|e| e.id != id && (slot.is_none() || e.slot != slot));
        self.exts.push(Ext { id, on, gone, pin, source, origin, slot, info, pending, icon });
    }

    fn save_exts(&mut self) {
        let v: Vec<Saved> = self
            .exts
            .iter()
            .map(|e| Saved {
                id: e.id.clone(),
                on: e.on,
                gone: e.gone,
                pin: e.pin,
                source: e.source,
                path: e.origin.clone(),
                dir: e.slot.clone(),
            })
            .collect();
        Self::store(&self.dir, &mut self.save_warned, &mut self.modals, "ekstensi.json", &v);
    }

    /// Yang terpasang, dengan nomor urutnya di daftar.
    fn live_exts(&self) -> impl Iterator<Item = (usize, &Ext)> {
        self.exts.iter().enumerate().filter(|(_, e)| !e.gone)
    }

    /// Samakan ekstensi di mesin web dengan daftar kita. Butuh satu tab situs yang menyala.
    /// Mengembalikan `true` bila ada tab non-burn yang tersinkron ke WebView2.
    pub(super) fn sync_exts(&mut self) -> bool {
        if self.exts.is_empty() || self.private {
            return false;
        }
        let Some(v) = self.tabs.iter().filter(|t| t.burn.is_none()).find_map(|t| t.view.as_ref()) else {
            return false;
        };
        v.sync_exts(self.exts.iter().map(|e| (e.id.clone(), e.folder(&self.dir), e.on, e.gone)).collect());
        true
    }

    /// Matikan sementara ekstensi proxy/VPN lain (yang memakai izin `proxy` seperti Urban VPN)
    /// agar `chrome.proxy.settings` miliknya tidak menimpa router Velora VPN.
    pub(super) fn disable_conflicting_proxy_exts(&mut self) -> Vec<String> {
        let mut names = Vec::new();
        for e in &mut self.exts {
            if !e.gone && e.on && e.info.wants().iter().any(|w| w == "proxy") {
                e.on = false;
                names.push(e.info.name.clone());
            }
        }
        if !names.is_empty() {
            self.save_exts();
            self.sync_exts();
        }
        names
    }

    fn ext_job(&mut self, f: impl FnOnce() -> Option<crx::Msg> + Send + 'static) {
        let (tx, hwnd) = (self.ext_tx.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            if let Some(m) = f() {
                let _ = tx.send(m);
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_EXT, WPARAM(0), LPARAM(0)) };
            }
        });
    }

    /// Cari versi baru ekstensi Web Store sekali sehari.
    pub(super) fn refresh_exts(&mut self) {
        let due = self.ext_asked.is_none_or(|t| t.elapsed() > Duration::from_secs(24 * 3600));
        if self.private || !self.set.updates || !due || self.ext_checking {
            return;
        }
        self.start_ext_check(false);
    }

    fn start_ext_check(&mut self, manual: bool) {
        if self.private || self.ext_checking {
            return;
        }
        let list: Vec<(String, Info)> = self
            .live_exts()
            .filter(|(_, e)| e.source == Source::Store)
            .map(|(_, e)| (e.id.clone(), e.info.clone()))
            .collect();
        if list.is_empty() {
            if manual {
                self.ext_checked_at = Some(now());
                self.modals.push(Modal::Msg(tr("Semua ekstensi sudah versi terbaru.").into()));
            }
            return;
        }
        self.ext_asked = Some(Instant::now());
        self.ext_checking = true;
        let dir = self.dir.clone();
        self.ext_job(move || {
            let mut updated = 0usize;
            let mut approvals = Vec::new();
            for (id, i) in list {
                match crx::refresh(&dir, &id, &i) {
                    crx::Refresh::None => {}
                    crx::Refresh::Staged => updated += 1,
                    crx::Refresh::NeedsApproval(new, added) => approvals.push((id, *new, added)),
                }
            }
            Some(crx::Msg::Refreshed { updated, approvals, manual, checked_at: now() })
        });
    }

    pub(super) fn ext_msg(&mut self) {
        while let Ok(m) = self.ext_rx.try_recv() {
            match m {
                crx::Msg::Ready(id, info, from_file) => {
                    self.ext_busy = None;
                    self.modals.push(Modal::AskExt(id, Box::new(info), from_file));
                }
                crx::Msg::Failed(e) => {
                    self.ext_busy = None;
                    self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Ekstensi tidak bisa dipasang."))));
                }
                crx::Msg::Refreshed { updated, approvals, manual, checked_at } => {
                    self.ext_checking = false;
                    self.ext_checked_at = Some(checked_at);
                    let need_count = approvals.len();
                    for (id, new, added) in approvals {
                        if let Some(e) = self.exts.iter_mut().find(|e| e.id == id && !e.gone) {
                            e.pending = Some((new, added));
                        }
                    }
                    if manual {
                        if updated > 0 {
                            self.modals.push(Modal::Msg(trf("{} pembaruan siap dipasang saat Velora dibuka ulang.", &[&updated])));
                        } else if need_count == 0 {
                            self.modals.push(Modal::Msg(tr("Semua ekstensi sudah versi terbaru.").into()));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn ext_event(&mut self, ev: ExtEv) {
        match ev {
            ExtEv::Install(id, from_file) => {
                let (dir, key) = (self.dir.clone(), id.clone());
                if let Err(e) = crx::swap(&dir, &key) {
                    self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Ekstensi tidak bisa dipasang."))));
                    return;
                }
                let src = if from_file { Source::File } else { Source::Store };
                match crx::read(&crx::folder(&dir, &key)) {
                    Ok(info) => self.push_ext(id, true, false, true, src, None, None, info, None),
                    Err(e) => return self.modals.push(Modal::Msg(e)),
                }
                self.save_exts();
                if !self.sync_exts() {
                    self.modals.push(Modal::Msg(tr("Ekstensi disimpan. Buka tab situs biasa agar aktif di mesin web.").into()));
                }
            }
            ExtEv::InstallFromStore(maybe_id, tab_id) => {
                if self.private {
                    self.modals.push(Modal::Msg(tr("Ekstensi tidak berjalan di jendela privat.").into()));
                    return;
                }
                let id = maybe_id.or_else(|| {
                    self.index(tab_id)
                        .and_then(|i| crx::store_id(&self.tabs[i].url).map(String::from))
                        .or_else(|| crx::store_id(&self.tabs[self.active].url).map(String::from))
                });
                let Some(id) = id else { return };
                self.start_store_install(id);
            }
            ExtEv::InstallCrxFile(path) => {
                if self.private || self.ext_busy.is_some() {
                    return;
                }
                if !self.set.dev_ext {
                    self.modals.push(Modal::Msg(tr("Aktifkan Mode pengembang untuk memasang berkas .crx lokal.").into()));
                    return;
                }
                self.ext_busy = Some("crx".into());
                let dir = self.dir.clone();
                self.ext_job(move || {
                    Some(match crx::fetch_file(&dir, &path) {
                        Ok((id, i)) => crx::Msg::Ready(id, i, true),
                        Err(e) => crx::Msg::Failed(e),
                    })
                });
            }
            ExtEv::InstallFolder(path) => {
                if self.private {
                    return;
                }
                if !self.set.dev_ext {
                    self.modals.push(Modal::Msg(tr("Aktifkan Mode pengembang untuk memuat folder ekstensi.").into()));
                    return;
                }
                let mut h = DefaultHasher::new();
                path.to_string_lossy().to_ascii_lowercase().hash(&mut h);
                let slot = format!("dev-{:016x}", h.finish());
                let info = match crx::stage_folder(&self.dir, &path, &slot) {
                    Ok(i) => i,
                    Err(e) => {
                        self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Ekstensi tidak bisa dipasang."))));
                        return;
                    }
                };
                // Jika folder yang sama sudah terpasang, muat ulang di tempat.
                if let Some(pos) = self.exts.iter().position(|e| !e.gone && e.slot.as_deref() == Some(&slot)) {
                    let old_id = self.exts[pos].id.clone();
                    let on = self.exts[pos].on;
                    let icon = info.icon.as_deref().and_then(Image::from_file);
                    let name = info.name.clone();
                    self.exts[pos].info = info;
                    self.exts[pos].icon = icon;
                    self.exts[pos].origin = Some(path);
                    self.save_exts();
                    let folder = self.exts[pos].folder(&self.dir);
                    let synced = if let Some(v) = self.tabs.iter().filter(|t| t.burn.is_none()).find_map(|t| t.view.as_ref()) {
                        v.reload_ext(old_id, folder, on);
                        true
                    } else {
                        false
                    };
                    let msg = if synced {
                        trf("{} sudah dimuat ulang.", &[&name])
                    } else {
                        trf("{} disimpan. Buka tab situs biasa untuk memuat ulang di mesin web.", &[&name])
                    };
                    self.modals.push(Modal::Msg(msg));
                    return;
                }
                self.push_ext(slot.clone(), true, false, true, Source::Folder, Some(path), Some(slot), info, None);
                self.save_exts();
                if !self.sync_exts() {
                    self.modals.push(Modal::Msg(tr("Ekstensi disimpan. Buka tab situs biasa agar aktif di mesin web.").into()));
                }
            }
            ExtEv::Reload(id) => {
                let Some(pos) = self.exts.iter().position(|e| e.id == id && !e.gone && e.source == Source::Folder) else { return };
                let (Some(origin), Some(slot)) = (self.exts[pos].origin.clone(), self.exts[pos].slot.clone()) else { return };
                if !origin.is_dir() {
                    self.modals.push(Modal::Msg(tr("Folder sumber tidak ditemukan.").into()));
                    return;
                }
                match crx::stage_folder(&self.dir, &origin, &slot) {
                    Ok(info) => {
                        let icon = info.icon.as_deref().and_then(Image::from_file);
                        let name = info.name.clone();
                        let on = self.exts[pos].on;
                        self.exts[pos].info = info;
                        self.exts[pos].icon = icon;
                        self.save_exts();
                        let folder = self.exts[pos].folder(&self.dir);
                        let synced = if let Some(v) = self.tabs.iter().filter(|t| t.burn.is_none()).find_map(|t| t.view.as_ref()) {
                            v.reload_ext(id, folder, on);
                            true
                        } else {
                            false
                        };
                        let msg = if synced {
                            trf("{} sudah dimuat ulang.", &[&name])
                        } else {
                            trf("{} disimpan. Buka tab situs biasa untuk memuat ulang di mesin web.", &[&name])
                        };
                        self.modals.push(Modal::Msg(msg));
                    }
                    Err(e) => self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Ekstensi tidak bisa dipasang.")))),
                }
            }
            ExtEv::ApproveUpdate(id) => {
                let Some(pos) = self.exts.iter().position(|e| e.id == id && !e.gone) else { return };
                if let Err(e) = crx::swap(&self.dir, &id) {
                    self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Ekstensi tidak bisa dipasang."))));
                    return;
                }
                let name = self.exts[pos].info.name.clone();
                if let Ok(info) = crx::read(&self.exts[pos].folder(&self.dir)) {
                    let icon = info.icon.as_deref().and_then(Image::from_file);
                    self.exts[pos].info = info;
                    self.exts[pos].icon = icon;
                }
                self.exts[pos].pending = None;
                let on = self.exts[pos].on;
                let folder = self.exts[pos].folder(&self.dir);
                if let Some(v) = self.tabs.iter().filter(|t| t.burn.is_none()).find_map(|t| t.view.as_ref()) {
                    v.reload_ext(id, folder, on);
                }
                self.modals.push(Modal::Msg(trf("Pembaruan {} disetujui. Buka ulang Velora atau muat ulang halaman agar versi baru aktif.", &[&name])));
            }
            ExtEv::RejectUpdate(id) => {
                crx::discard(&self.dir, &id);
                if let Some(e) = self.exts.iter_mut().find(|e| e.id == id) {
                    e.pending = None;
                }
            }
            ExtEv::Added(id, r) => {
                let name = self.exts.iter().find(|e| e.id == id).map(|e| e.info.name.clone()).unwrap_or_default();
                match r {
                    Ok((real_id, notify)) => {
                        if real_id != id {
                            if let Some(e) = self.exts.iter_mut().find(|e| e.id == id) {
                                e.id = real_id.clone();
                            }
                            if self.ext_detail.as_deref() == Some(id.as_str()) {
                                self.ext_detail = Some(real_id);
                            }
                            self.save_exts();
                        }
                        if notify {
                            self.modals.push(Modal::Msg(trf("{} sudah terpasang. Muat ulang halaman yang sudah terbuka supaya ikut berjalan di sana.", &[&name])));
                        }
                    }
                    Err(e) => {
                        let folder = self.exts.iter().find(|e| e.id == id).map(|e| e.folder(&self.dir));
                        self.exts.retain(|e| e.id != id);
                        if self.ext_detail.as_deref() == Some(id.as_str()) {
                            self.ext_detail = None;
                        }
                        self.save_exts();
                        if let Some(f) = folder {
                            let _ = std::fs::remove_dir_all(f);
                        }
                        self.modals.push(Modal::Msg(format!("{} {name}\n\n{e}", tr("Ekstensi tidak bisa dipasang."))));
                    }
                }
            }
            ExtEv::Gone(id) => {
                let old_slot = self.exts.iter().find(|e| e.id == id).map(|e| e.slot_key().to_string());
                self.exts.retain(|e| e.id != id);
                if self.ext_detail.as_deref() == Some(id.as_str()) {
                    self.ext_detail = None;
                }
                self.save_exts();
                let key = old_slot.as_deref().unwrap_or(&id);
                if crx::is_safe_slot(key) {
                    let _ = std::fs::remove_dir_all(crx::folder(&self.dir, key));
                    crx::discard(&self.dir, key);
                }
            }
            ExtEv::Remove(id) => {
                if let Some(e) = self.exts.iter_mut().find(|e| e.id == id) {
                    e.gone = true;
                    e.icon = None;
                    e.pending = None;
                }
                if self.ext_detail.as_deref() == Some(id.as_str()) {
                    self.ext_detail = None;
                }
                self.save_exts();
                if !self.sync_exts() {
                    self.modals.push(Modal::Msg(tr("Ekstensi ditandai terhapus. Buka tab situs biasa agar dilepas dari mesin web.").into()));
                }
            }
            ExtEv::Open(id) => self.open_ext(&id),
            ExtEv::Pin(id) => {
                if let Some(e) = self.exts.iter_mut().find(|e| e.id == id) {
                    e.pin = !e.pin;
                }
                self.save_exts();
            }
            ExtEv::Switch(id) => {
                if let Some(e) = self.exts.iter_mut().find(|e| e.id == id && !e.gone) {
                    e.on = !e.on;
                }
                self.save_exts();
                if !self.sync_exts() {
                    self.modals.push(Modal::Msg(tr("Perubahan ekstensi disimpan. Buka tab situs biasa agar diterapkan di mesin web.").into()));
                }
            }
            ExtEv::Confirm(id) => self.modals.push(Modal::AskExtGone(id)),
            ExtEv::Blur(h) => {
                if self.ext_pop.as_ref().is_some_and(|p| p.hwnd.0 as isize == h) {
                    self.ext_pop = None;
                }
            }
            ExtEv::Size(w, h) => self.size_ext(w, h),
        }
    }

    fn start_store_install(&mut self, id: String) {
        if self.live_exts().any(|(_, e)| e.id == id) {
            return self.open_page(Page::Extensions);
        }
        if self.ext_busy.is_some() {
            return;
        }
        self.ext_busy = Some(id.clone());
        let dir = self.dir.clone();
        self.ext_job(move || {
            Some(match crx::fetch(&dir, &id) {
                Ok(i) => crx::Msg::Ready(id, i, false),
                Err(e) => crx::Msg::Failed(e),
            })
        });
    }

    pub(super) fn ext_act(&mut self, i: usize, what: u8) {
        match what {
            INSTALL => {
                let Some(id) = crx::store_id(&self.cur().url).map(String::from) else { return };
                self.start_store_install(id);
            }
            SHOP => self.open_new(crx::STORE),
            PUZZLE => self.modals.push(Modal::ExtMenu),
            CHECK => self.start_ext_check(true),
            DEV_MODE => {
                self.set.dev_ext = !self.set.dev_ext;
                self.save_settings();
            }
            LOAD_FOLDER => self.modals.push(Modal::PickExtFolder),
            LOAD_CRX => self.modals.push(Modal::PickCrx),
            BACK => {
                self.ext_detail = None;
                self.scroll = 0;
            }
            OPEN => {
                if let Some(id) = self.exts.get(i).filter(|e| !e.gone).map(|e| e.id.clone()) {
                    self.open_ext(&id);
                }
            }
            _ => {
                let Some(e) = self.exts.get_mut(i).filter(|e| !e.gone) else { return };
                let id = e.id.clone();
                match what {
                    SWITCH => {
                        e.on = !e.on;
                        self.save_exts();
                        if !self.sync_exts() {
                            self.modals.push(Modal::Msg(tr("Perubahan ekstensi disimpan. Buka tab situs biasa agar diterapkan di mesin web.").into()));
                        }
                    }
                    PIN => {
                        e.pin = !e.pin;
                        self.save_exts();
                    }
                    REMOVE => self.modals.push(Modal::AskExtGone(id)),
                    OPTIONS => {
                        let u = format!("chrome-extension://{id}/{}", e.info.options);
                        self.open_new(&u);
                    }
                    APPROVE => self.ext_event(ExtEv::ApproveUpdate(id)),
                    REJECT => self.ext_event(ExtEv::RejectUpdate(id)),
                    RELOAD => self.ext_event(ExtEv::Reload(id)),
                    DETAIL => {
                        self.ext_detail = Some(id);
                        self.scroll = 0;
                    }
                    SHOW_DIR => {
                        let candidate = e.origin.clone().filter(|p| p.is_dir()).unwrap_or_else(|| e.folder(&self.dir));
                        if let Ok(p) = std::fs::canonicalize(&candidate) {
                            if p.is_dir() {
                                let root = std::env::var_os("SystemRoot")
                                    .filter(|s| !s.is_empty())
                                    .map(std::path::PathBuf::from)
                                    .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
                                let _ = std::process::Command::new(root.join("explorer.exe")).arg(p).spawn();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn open_ext(&mut self, id: &str) {
        let Some(e) = self.exts.iter().find(|e| e.id == id && !e.gone) else { return };
        let page = if e.info.popup.is_empty() { &e.info.options } else { &e.info.popup };
        if page.is_empty() || !e.on {
            return self.open_page(Page::Extensions);
        }
        let url = format!("chrome-extension://{id}/{page}");
        let env = self.env.clone().filter(|_| !e.info.popup.is_empty());
        let Some(env) = env else { return self.open_new(&url) };
        let at = self
            .hits
            .iter()
            .rev()
            .find(|h| h.1 == Hit::Ext(0, PUZZLE))
            .or_else(|| self.hits.iter().rev().find(|h| h.1 == Hit::Menu))
            .map_or(RECT::default(), |h| h.0);
        let mut p = POINT { x: at.right, y: at.bottom + self.s(6) };
        let (w, h) = (self.s(360), self.s(420));
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
            let Ok(hwnd) = CreateWindowExW(WS_EX_TOOLWINDOW, crate::EXTWIN, None, WS_POPUP, p.x - w, p.y, w, h, Some(self.hwnd), None, None, None) else {
                return;
            };
            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
            self.ext_pop = Some(ExtPop { hwnd, url, view: None, right: p.x, top: p.y });
            let _ = ShowWindow(hwnd, SW_SHOW);
            if let Err(e) = engine::create_view(&env, hwnd, POP_ID, false) {
                self.ext_pop = None;
                self.modals.push(Modal::Msg(format!("{}\n\n{e}", tr("Halaman tidak bisa dibuka."))));
            }
        }
    }

    pub(super) fn ext_view(&mut self, ctl: ICoreWebView2Controller) {
        let (Some(p), Some(env)) = (&mut self.ext_pop, &self.env) else {
            let _ = unsafe { ctl.Close() };
            return;
        };
        if let Ok(mut v) = View::new(ctl, env, POP_ID) {
            let mut r = RECT::default();
            let _ = unsafe { GetClientRect(p.hwnd, &mut r) };
            v.bounds(r);
            v.show(true);
            v.go(&p.url);
            v.focus();
            p.view = Some(v);
        }
    }

    pub(super) fn ext_loaded(&mut self) {
        if let Some(v) = self.ext_pop.as_ref().and_then(|p| p.view.as_ref()) {
            v.measure(120);
            v.measure(900);
        }
    }

    /// Sesuaikan jendela dengan isi halamannya, dengan batas yang sama seperti Chrome.
    fn size_ext(&mut self, w: i32, h: i32) {
        let (w, h) = (self.s(w.clamp(240, 800)), self.s(h.clamp(80, 600)));
        let Some(p) = &self.ext_pop else { return };
        let (left, top) = unsafe {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let max_left = (mi.rcWork.right - w).max(mi.rcWork.left);
            let max_top = (mi.rcWork.bottom - h).max(mi.rcWork.top);
            ((p.right - w).clamp(mi.rcWork.left, max_left), p.top.clamp(mi.rcWork.top, max_top))
        };
        let _ = unsafe { SetWindowPos(p.hwnd, None, left, top, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
        if let Some(v) = &p.view {
            v.bounds(rect(0, 0, w, h));
        }
    }

    // ---- tampilan ----

    /// Lebar gugus ekstensi di toolbar: tombol puzzle + satu ikon per ekstensi tersemat.
    pub(super) fn ext_w(&self) -> i32 {
        if self.live_exts().next().is_some() {
            self.s(38) + self.ext_bar().len() as i32 * self.s(34)
        } else {
            0
        }
    }

    /// Ekstensi yang ikonnya tampil di toolbar (tersemat), dengan nomor urut dan status aktif.
    pub(super) fn ext_bar(&self) -> Vec<(usize, bool)> {
        self.live_exts().filter(|(_, e)| e.pin).map(|(i, e)| (i, e.on)).collect()
    }

    /// Ikon asli ekstensi ke-i, bila berhasil dimuat dari manifest.
    pub(super) fn ext_icon(&self, i: usize) -> Option<&Image> {
        self.exts.get(i).and_then(|e| e.icon.as_ref())
    }

    /// Data satu ekstensi untuk menu klik-kanan: (id, nama, aktif, tersemat).
    pub(super) fn ext_at(&self, i: usize) -> Option<(String, String, bool, bool)> {
        self.exts.get(i).filter(|e| !e.gone).map(|e| (e.id.clone(), e.info.name.clone(), e.on, e.pin))
    }

    /// Tombol pasang di kotak alamat, saat halaman ekstensi di Chrome Web Store terbuka.
    pub(super) fn ext_offer(&self) -> Option<&'static str> {
        let t = &self.tabs[self.active];
        if self.private || t.page != Page::Web {
            return None;
        }
        let id = crx::store_id(&t.url)?;
        Some(if self.live_exts().any(|(_, e)| e.id == id) {
            "Terpasang"
        } else if self.ext_busy.is_some() {
            "Mengunduh…"
        } else {
            "Pasang di Velora"
        })
    }

    pub(super) fn ext_items(&self) -> Vec<(String, String, bool)> {
        self.live_exts().map(|(_, e)| (e.id.clone(), e.info.name.clone(), e.on)).collect()
    }

    fn paint_ext_pending(&mut self, c: &Canvas, i: usize, x: i32, y: i32, w: i32) -> i32 {
        let Some((new_ver, name, old_ver, added)) = self.exts.get(i).and_then(|e| {
            let (new, added) = e.pending.as_ref()?;
            let display_added = if added.is_empty() {
                new.wants()
                    .iter()
                    .filter(|w| !e.info.wants().contains(w))
                    .cloned()
                    .collect()
            } else {
                added.clone()
            };
            Some((new.version.clone(), e.info.name.clone(), e.info.version.clone(), display_added))
        }) else {
            return y;
        };
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let lines = added.len().max(1) as i32;
        let h = s(86) + lines * s(20);
        let r = rect(x, y, w, h);
        c.round(&r, s(16), op(lerp(k.field, self.ac(), 0.14)));
        c.ring(&r, s(16), s(1), op(self.ac()), op(self.ac()));
        let bw_rej = c.text_width(tr("Tolak"), &self.fonts.semi) + s(40);
        let bw_app = c.text_width(tr("Setujui"), &self.fonts.semi) + s(40);
        let rx_rej = r.right - s(16) - bw_rej;
        let rx_app = rx_rej - s(8) - bw_app;
        self.pill(c, rect(rx_app, r.top + s(16), bw_app, s(34)), "", "Setujui", Hit::Ext(i, APPROVE), true);
        self.pill(c, rect(rx_rej, r.top + s(16), bw_rej, s(34)), "", "Tolak", Hit::Ext(i, REJECT), false);
        let title = trf("{} butuh izin baru", &[&name]);
        let sub = trf("Versi {} ke {}", &[&old_ver, &new_ver]);
        c.text(&title, &RECT { left: r.left + s(18), top: r.top + s(12), right: rx_app - s(8), bottom: r.top + s(34) }, &self.fonts.bold, k.text, LEFT);
        c.text(&sub, &RECT { left: r.left + s(18), top: r.top + s(34), right: rx_app - s(8), bottom: r.top + s(54) }, &self.fonts.small, k.dim, LEFT);
        let mut py = r.top + s(60);
        if added.is_empty() {
            c.text(tr("Ekstensi ini tidak meminta izin khusus."), &rect(r.left + s(18), py, w - s(36), s(20)), &self.fonts.small, k.text, LEFT);
        } else {
            for a in &added {
                c.text(&format!("·  {a}"), &rect(r.left + s(18), py, w - s(36), s(20)), &self.fonts.small, k.text, LEFT);
                py += s(20);
            }
        }
        r.bottom + s(10)
    }

    pub(super) fn paint_exts(&mut self, buf: &Surface) {
        if let Some(detail_id) = self.ext_detail.clone() {
            if let Some(idx) = self.exts.iter().position(|e| e.id == detail_id && !e.gone) {
                self.paint_ext_detail(buf, idx);
                return;
            }
            self.ext_detail = None;
        }
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let area = self.content;
        let (ga, gb) = self.grad();
        c.fill(&area, k.page);
        let w = s(860).min(area.right - s(40));
        let x = (area.right - w) / 2;
        let rh = s(82);
        let list: Vec<usize> = self.live_exts().map(|(i, _)| i).collect();
        let y0 = area.top + s(20) - self.scroll;
        let hero = rect(x, y0, w, s(104));
        let mut sub = trf("{} terpasang", &[&list.len()]);
        if let Some(ts) = self.ext_checked_at {
            sub.push_str("  ·  ");
            sub.push_str(&trf("Terakhir dicek {}", &[&when(ts)]));
        }
        self.hero(&c, hero, tr("Ekstensi"), &sub, "\u{EA86}");
        let bw = c.text_width("Chrome Web Store", &self.fonts.semi) + s(62);
        self.pill(&c, rect(hero.right - s(168) - bw, y0 + s(33), bw, s(38)), "\u{E719}", "Chrome Web Store", Hit::Ext(0, SHOP), false);

        // Baris alat: Periksa pembaruan + Mode pengembang (+ Muat folder & Pasang .crx bila aktif).
        let mut y = y0 + s(116);
        if !self.private {
            let bar = rect(x, y, w, s(52));
            self.card(&c, &bar, 0.0);
            let cy = (bar.top + bar.bottom) / 2;
            let chk_label = if self.ext_checking { "Memeriksa…" } else { "Periksa pembaruan" };
            let cw = c.text_width(tr(chk_label), &self.fonts.semi) + s(56);
            let mut bx = bar.left + s(14);
            self.pill(&c, rect(bx, cy - s(17), cw, s(34)), "\u{E72C}", chk_label, Hit::Ext(0, CHECK), false);
            bx += cw + s(8);
            if self.set.dev_ext {
                let fw = c.text_width(tr("Muat folder"), &self.fonts.semi) + s(56);
                self.pill(&c, rect(bx, cy - s(17), fw, s(34)), "\u{E8B7}", "Muat folder", Hit::Ext(0, LOAD_FOLDER), false);
                bx += fw + s(8);
                let pw = c.text_width(tr("Pasang .crx"), &self.fonts.semi) + s(56);
                self.pill(&c, rect(bx, cy - s(17), pw, s(34)), "\u{E7B8}", "Pasang .crx", Hit::Ext(0, LOAD_CRX), false);
            }
            // Sakelar Mode pengembang di sisi kanan baris alat.
            let dev_on = self.set.dev_ext;
            let sw = rect(bar.right - s(16) - s(46), cy - s(13), s(46), s(26));
            if dev_on {
                c.round2(&sw, s(13), ga, gb);
            } else {
                c.round(&sw, s(13), op(lerp(k.hover, k.dim, 0.35)));
            }
            c.round(&rect(sw.left + if dev_on { s(23) } else { s(3) }, sw.top + s(3), s(20), s(20)), s(10), 0xffff_ffff);
            let dw = c.text_width(tr("Mode pengembang"), &self.fonts.small) + s(12);
            c.text(tr("Mode pengembang"), &rect(sw.left - dw, cy - s(10), dw, s(20)), &self.fonts.small, k.dim, RIGHT);
            self.hits.push((RECT { left: sw.left - dw, top: bar.top, right: bar.right, bottom: bar.bottom }, Hit::Ext(0, DEV_MODE)));
            y = bar.bottom + s(12);
        }

        // E1: Kartu persetujuan izin baru di atas daftar.
        for &i in &list {
            if self.exts[i].pending.is_some() {
                y = self.paint_ext_pending(&c, i, x, y, w);
            }
        }

        if list.is_empty() {
            let m = if self.private {
                "Ekstensi tidak berjalan di jendela privat."
            } else {
                "Belum ada ekstensi. Buka Chrome Web Store, pilih satu, lalu klik Pasang di Velora."
            };
            self.empty(&c, rect(x, y, w, s(160)), "\u{EA86}", tr(m));
            y += s(170);
        }
        for i in list {
            let r = rect(x, y, w, rh - s(10));
            y += rh;
            if r.top > area.bottom {
                continue;
            }
            if r.bottom < area.top {
                continue;
            }
            let hover_card = self.glow(Hit::Ext(i, DETAIL));
            self.card(&c, &r, hover_card * 0.5);
            self.hits.push((r, Hit::Ext(i, DETAIL)));
            let (on, name, about, more, is_folder, risk_badge) = {
                let e = &self.exts[i];
                (
                    e.on,
                    format!("{}  {}", e.info.name, e.info.version),
                    e.info.about.clone(),
                    !e.info.options.is_empty(),
                    e.source == Source::Folder,
                    e.info.risk_badge(),
                )
            };
            let cy = (r.top + r.bottom) / 2;
            match &self.exts[i].icon {
                Some(m) => c.image(m, &rect(x + s(18), cy - s(18), s(36), s(36))),
                None => self.chip(&c, x + s(18), cy, s(36), "\u{EA86}"),
            }
            let mut end = r.right - s(18);
            let t = rect(end - s(46), cy - s(13), s(46), s(26));
            if on {
                c.round2(&t, s(13), ga, gb);
            } else {
                c.round(&t, s(13), op(lerp(k.hover, k.dim, 0.35)));
            }
            c.round(&rect(t.left + if on { s(23) } else { s(3) }, t.top + s(3), s(20), s(20)), s(10), 0xffff_ffff);
            self.hits.push((inset(&t, -s(6)), Hit::Ext(i, SWITCH)));
            end = t.left - s(12);
            self.button(&c, rect(end - s(34), cy - s(17), s(34), s(34)), "\u{E74D}", Hit::Ext(i, REMOVE), true, Some(k.dim));
            end -= s(38);
            if is_folder {
                self.button(&c, rect(end - s(34), cy - s(17), s(34), s(34)), "\u{E72C}", Hit::Ext(i, RELOAD), true, Some(k.dim));
                end -= s(38);
            }
            if more && on {
                self.button(&c, rect(end - s(34), cy - s(17), s(34), s(34)), "\u{E713}", Hit::Ext(i, OPTIONS), true, Some(k.dim));
                end -= s(38);
            }
            let pinned = self.exts[i].pin;
            let pc = if pinned { self.ac() } else { k.dim };
            self.button(&c, rect(end - s(34), cy - s(17), s(34), s(34)), "\u{E718}", Hit::Ext(i, PIN), true, Some(pc));
            end -= s(38);
            let l = x + s(70);
            let mut name_right = end - s(8);
            if let Some(badge) = risk_badge {
                let bt = tr(badge);
                let bw = c.text_width(bt, &self.fonts.small) + s(16);
                let nw = c.text_width(&name, &self.fonts.bold);
                if l + nw + s(10) + bw <= name_right {
                    let br = rect(l + nw + s(10), cy - s(21), bw, s(20));
                    c.round(&br, s(10), op(lerp(k.field, 0xe85a2c, if self.dark { 0.24 } else { 0.14 })));
                    c.text(bt, &br, &self.fonts.small, if self.dark { 0xffa06b } else { 0xc23a12 }, CENTER);
                    name_right = br.left - s(8);
                }
            }
            c.text(&name, &RECT { left: l, top: cy - s(22), right: name_right, bottom: cy }, &self.fonts.bold, if on { k.text } else { k.dim }, LEFT);
            c.text(&about, &RECT { left: l, top: cy, right: end - s(8), bottom: cy + s(20) }, &self.fonts.small, k.dim, LEFT);
        }
        let total = y + self.scroll - area.top + s(24);
        self.scroll_max = (total - (area.bottom - area.top)).max(0);
    }

    /// E4: Halaman detail satu ekstensi.
    fn paint_ext_detail(&mut self, buf: &Surface, i: usize) {
        let c = Canvas::new(buf.dc);
        let k = self.col();
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let area = self.content;
        let (ga, gb) = self.grad();
        c.fill(&area, k.page);
        let w = s(860).min(area.right - s(40));
        let x = (area.right - w) / 2;
        let mut y = area.top + s(20) - self.scroll;

        // Tombol Kembali
        let bw = c.text_width(tr("Kembali"), &self.fonts.semi) + s(56);
        self.pill(&c, rect(x, y, bw, s(36)), "\u{E72B}", "Kembali", Hit::Ext(0, BACK), false);
        y += s(48);

        let (id, name, version, about, on, pin, source, origin, more, access, wants, risk_badge, risk_warn) = {
            let e = &self.exts[i];
            (
                e.id.clone(),
                e.info.name.clone(),
                e.info.version.clone(),
                e.info.about.clone(),
                e.on,
                e.pin,
                e.source,
                e.origin.clone(),
                !e.info.options.is_empty(),
                e.info.access.clone(),
                e.info.wants().to_vec(),
                e.info.risk_badge(),
                e.info.risk_warning(),
            )
        };

        // Kartu judul ekstensi
        let head = rect(x, y, w, s(96));
        self.card(&c, &head, 0.0);
        let cy = (head.top + head.bottom) / 2;
        match &self.exts[i].icon {
            Some(m) => c.image(m, &rect(x + s(22), cy - s(24), s(48), s(48))),
            None => self.chip(&c, x + s(22), cy, s(48), "\u{EA86}"),
        }
        let sw = rect(head.right - s(22) - s(46), cy - s(13), s(46), s(26));
        if on {
            c.round2(&sw, s(13), ga, gb);
        } else {
            c.round(&sw, s(13), op(lerp(k.hover, k.dim, 0.35)));
        }
        c.round(&rect(sw.left + if on { s(23) } else { s(3) }, sw.top + s(3), s(20), s(20)), s(10), 0xffff_ffff);
        self.hits.push((inset(&sw, -s(6)), Hit::Ext(i, SWITCH)));
        c.text(&name, &RECT { left: x + s(86), top: head.top + s(18), right: sw.left - s(16), bottom: head.top + s(50) }, &self.fonts.head, k.text, LEFT);
        c.text(&format!("v{version}"), &RECT { left: x + s(86), top: head.top + s(54), right: sw.left - s(16), bottom: head.top + s(78) }, &self.fonts.small, k.dim, LEFT);
        y = head.bottom + s(12);

        // Pembaruan menunggu persetujuan izin baru (bila ada)
        if self.exts[i].pending.is_some() {
            y = self.paint_ext_pending(&c, i, x, y, w);
        }

        // Kartu informasi (deskripsi, ID, sumber)
        let desc_h = if about.is_empty() { 0 } else { c.para_height(&about, w - s(36), &self.fonts.ui) + s(12) };
        let src_text = match source {
            Source::Store => "Chrome Web Store".to_string(),
            Source::File => tr("Berkas .crx").to_string(),
            Source::Folder => match &origin {
                Some(p) => format!("{}  ·  {}", tr("Folder lokal"), p.display()),
                None => tr("Folder lokal").to_string(),
            },
        };
        let info_card = rect(x, y, w, s(88) + desc_h);
        self.card(&c, &info_card, 0.0);
        let mut iy = info_card.top + s(16);
        if !about.is_empty() {
            c.para(&about, &rect(x + s(18), iy, w - s(36), desc_h), &self.fonts.ui, k.text);
            iy += desc_h;
        }
        c.text(&format!("{}:  {id}", tr("ID Ekstensi")), &rect(x + s(18), iy, w - s(36), s(22)), &self.fonts.small, k.dim, LEFT);
        iy += s(26);
        c.text(&format!("{}:  {src_text}", tr("Sumber")), &rect(x + s(18), iy, w - s(36), s(22)), &self.fonts.small, k.dim, LEFT);
        y = info_card.bottom + s(12);

        // Kartu izin lengkap (+ peringatan izin luas/sensitif & izin manifest mentah saat Mode pengembang aktif)
        let perm_lines = access.len().max(1) as i32;
        let warn_h = if risk_warn.is_some() { s(42) } else { 0 };
        let raw_text = (self.set.dev_ext && !wants.is_empty()).then(|| wants.join(", "));
        let raw_para_h = raw_text.as_deref().map_or(0, |rt| c.para_height(rt, w - s(36), &self.fonts.small));
        let raw_h = if raw_text.is_some() { s(34) + raw_para_h } else { 0 };
        let perm_card = rect(x, y, w, s(56) + warn_h + perm_lines * s(24) + raw_h);
        self.card(&c, &perm_card, 0.0);
        c.text(tr("Izin"), &rect(x + s(18), perm_card.top + s(14), w - s(36), s(26)), &self.fonts.bold, k.text, LEFT);
        if let Some(badge) = risk_badge {
            let bt = tr(badge);
            let bw = c.text_width(bt, &self.fonts.small) + s(18);
            let br = rect(perm_card.right - s(18) - bw, perm_card.top + s(15), bw, s(22));
            c.round(&br, s(11), op(lerp(k.field, 0xe85a2c, if self.dark { 0.26 } else { 0.14 })));
            c.text(bt, &br, &self.fonts.small, if self.dark { 0xffa06b } else { 0xc23a12 }, CENTER);
        }
        let mut py = perm_card.top + s(46);
        if let Some(warn) = risk_warn {
            let wr = rect(x + s(18), py, w - s(36), s(32));
            let warn_col = if self.dark { 0xffa06b } else { 0xc23a12 };
            c.round(&wr, s(10), op(lerp(k.field, 0xe85a2c, if self.dark { 0.20 } else { 0.10 })));
            c.ring(&wr, s(10), s(1), op(0xe85a2c), op(0xe85a2c));
            c.text("\u{E7BA}", &rect(wr.left + s(10), wr.top, s(20), s(32)), &self.fonts.icon, warn_col, CENTER);
            c.text(tr(warn), &RECT { left: wr.left + s(34), top: wr.top, right: wr.right - s(10), bottom: wr.bottom }, &self.fonts.small, warn_col, LEFT);
            py += warn_h;
        }
        if access.is_empty() {
            c.text(tr("Ekstensi ini tidak meminta izin khusus."), &rect(x + s(18), py, w - s(36), s(22)), &self.fonts.ui, k.dim, LEFT);
            py += s(24);
        } else {
            for a in &access {
                c.text(&format!("·  {a}"), &rect(x + s(18), py, w - s(36), s(22)), &self.fonts.ui, k.text, LEFT);
                py += s(24);
            }
        }
        if let Some(rt) = &raw_text {
            py += s(8);
            c.text(tr("Izin manifest mentah"), &rect(x + s(18), py, w - s(36), s(20)), &self.fonts.semi, k.dim, LEFT);
            py += s(22);
            c.para(rt, &rect(x + s(18), py, w - s(36), raw_para_h), &self.fonts.small, k.dim);
        }
        y = perm_card.bottom + s(14);

        // Baris tombol aksi detail
        let mut bx = x;
        let mut by = y;
        let mut add_btn = |this: &mut Self, glyph: &str, label: &str, what: u8, primary: bool| {
            let bw = c.text_width(tr(label), &this.fonts.semi) + s(56);
            if bx + bw > x + w {
                bx = x;
                by += s(44);
            }
            this.pill(&c, rect(bx, by, bw, s(36)), glyph, label, Hit::Ext(i, what), primary);
            bx += bw + s(10);
        };
        if more && on {
            add_btn(self, "\u{E713}", "Opsi", OPTIONS, true);
        }
        add_btn(self, "\u{E8B7}", "Buka folder", SHOW_DIR, false);
        if source == Source::Folder {
            add_btn(self, "\u{E72C}", "Muat ulang", RELOAD, false);
        } else if source == Source::Store {
            add_btn(self, "\u{E72C}", "Periksa pembaruan", CHECK, false);
        }
        let pin_label = if pin { "Lepas dari toolbar" } else { "Sematkan ke toolbar" };
        add_btn(self, "\u{E718}", pin_label, PIN, false);
        add_btn(self, "\u{E74D}", "Hapus", REMOVE, false);

        let total = by + s(56) + self.scroll - area.top;
        self.scroll_max = (total - (area.bottom - area.top)).max(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrasi_ekstensi_lama() {
        let legacy = br#"[{"id":"ddkjiahejlhfcafbddmgiahcphecmpfh","on":true}]"#;
        let list: Vec<Saved> = serde_json::from_slice(legacy).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "ddkjiahejlhfcafbddmgiahcphecmpfh");
        assert!(list[0].on && list[0].pin && !list[0].gone);
        assert_eq!(list[0].source, Source::Store);
        assert!(list[0].path.is_none() && list[0].dir.is_none());
    }
}
