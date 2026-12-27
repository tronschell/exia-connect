use crate::{
    account::{self, Account, Challenge},
    device::{self, Device},
    installer::{self, Away, Changed, Ready},
    notice::{self, Known, Notices},
    release::{self, Platform, Release, Transfer},
    tvs::Tvs,
    wireless::Wireless,
};
use anyhow::{Context, Result, ensure};
use async_channel::{Receiver, Sender};
use isideload::{
    auth::apple_account::TwoFactorCallbackParams,
    util::{keyring_storage::KeyringStorage, storage::SideloadingStorage},
};
use chrono::Timelike;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};
use zeroize::Zeroizing;

#[derive(Default, Clone)]
pub struct Config {
    pub desktop: Option<(String, String)>,
    pub ios: Option<Release>,
    pub tv: Option<Release>,
    pub mac: Option<Release>,
    pub tv_missing: bool,
    pub mac_missing: bool,
}
impl Config {
    pub fn for_device(&self, d: &Device) -> Option<&Release> {
        if d.tv {
            self.tv.as_ref()
        } else {
            self.ios.as_ref()
        }
    }
}

pub struct Row {
    pub device: Device,
    pub bundle: Option<String>,
    pub installed: Option<(String, String)>,
    pub expires: Option<SystemTime>,
    pub blocked: bool,
}
#[derive(Clone)]
pub struct Pending {
    pub device: Device,
    pub release: Release,
    pub bundle: Option<String>,
    pub verb: &'static str,
}
pub enum Action {
    Check,
    Refresh,
    Restore,
    Login(String, Zeroizing<String>, Option<Pending>),
    SignOut,
    Team(usize),
    Install(Device, Release),
    UpdateAll(Vec<(Device, Release)>),
    Pair(Device),
    Auto(bool),
    Wireless(bool),
    #[cfg(target_os = "macos")]
    DownloadMac(Release),
}
pub enum Event {
    Devices(Vec<Row>, Vec<Known>, bool, Option<String>),
    Releases(Config, bool),
    Signing(Vec<String>, usize, bool),
    Challenge(TwoFactorCallbackParams, Challenge),
    PairCode(String, PairReply),
    Progress(String, String, Option<Transfer>),
    Installed(String, (String, String), SystemTime),
    Attention(String),
    Message(String),
    Failed(String),
    Done,
    UpdateReady(crate::update::Staged),
    UpdateFailed(String, String),
}

// The key is a digest of the original target, never an Apple login or a password.
// Only bind a receipt to an exact build that Connect has installed and verified.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Receipt {
    version: Release,
    expires: SystemTime,
    #[serde(default = "here")]
    here: bool,
}
fn team_of(bundle: &str) -> Option<&str> {
    bundle.rsplit('.').next()
}
fn here() -> bool {
    true
}
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct Copy {
    pub bundle: String,
    pub version: (String, String),
    pub expires: Option<SystemTime>,
    pub known: bool,
    pub read: SystemTime,
}
struct Plan {
    receipt: Receipt,
    next_attempt: Option<SystemTime>,
    failed: u32,
    missed: u32,
}
impl Plan {
    fn fail(&mut self) -> u32 {
        self.failed += 1;
        self.wait(1800 * (1 << self.failed.min(4)));
        self.failed
    }
    fn wait(&mut self, secs: u64) {
        self.next_attempt = Some(SystemTime::now() + Duration::from_secs(secs));
    }
    fn new(receipt: Receipt) -> Self {
        Self { receipt, next_attempt: None, failed: 0, missed: 0 }
    }
    fn due(&self) -> bool {
        let tv = self.receipt.version.platform == Platform::Tv;
        let early = if self.receipt.here { 0 } else { 1 };
        let left = self.receipt.expires.duration_since(SystemTime::now()).unwrap_or_default();
        left <= Duration::from_secs((renew_days(tv) - early) * 86400)
            // Renewing can switch a sleeping TV on, so it doesn't happen at night unless Exia is about to expire.
            && (!tv || left <= DAY || (10..21).contains(&chrono::Local::now().hour()))
            && self.next_attempt.is_none_or(|t| SystemTime::now() >= t)
    }
}
pub type PairReply = tokio::sync::oneshot::Sender<Option<String>>;
// Early enough that a few bad days at Apple don't cost anyone their app.
const RENEW_DAYS: u64 = 5;
const RENEW_TV_DAYS: u64 = 3;
pub fn renew_days(tv: bool) -> u64 {
    if tv { RENEW_TV_DAYS } else { RENEW_DAYS }
}
const DAY: Duration = Duration::from_secs(86400);
const MINUTE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_secs(3600);
const GIVE_UP: Duration = Duration::from_secs(3 * 86400);
const FRESH: Duration = Duration::from_secs(15 * 60);
const RENEWAL_STORE: &str = "com.projectexia.connect.renewals";

// Time by the clock. Instant stands still while a Mac sleeps, so an overnight
// sleep would look like a minute. A clock set back counts as time passed.
pub fn since(t: SystemTime) -> Duration {
    t.elapsed().unwrap_or(Duration::MAX)
}

fn receipt_key(bundle: &str, d: &Device) -> String {
    Sha256::digest(format!("{bundle}/{}", d.id()))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn saved(bundle: &str, d: &Device) -> Option<Receipt> {
    let data = KeyringStorage::new(RENEWAL_STORE.into())
        .retrieve(&receipt_key(bundle, d))
        .ok()??;
    let r: Receipt = serde_json::from_str(&data).ok()?;
    let platform = if d.tv { Platform::Tv } else { Platform::Ios };
    r.version.check(platform).ok()?;
    Some(r)
}
fn save(bundle: &str, d: &Device, r: Option<&Receipt>) -> bool {
    let store = KeyringStorage::new(RENEWAL_STORE.into());
    let key = receipt_key(bundle, d);
    if let Some(r) = r {
        serde_json::to_string(r).is_ok_and(|v| store.store(&key, &v).is_ok())
    } else {
        store.delete(&key).is_ok()
    }
}
static STOP_SIGN_IN: tokio::sync::Notify = tokio::sync::Notify::const_new();
pub fn stop_sign_in() {
    STOP_SIGN_IN.notify_waiters();
}
static OPEN: AtomicBool = AtomicBool::new(false);
static OPENED: tokio::sync::Notify = tokio::sync::Notify::const_new();
pub fn open(yes: bool) {
    OPEN.store(yes, Ordering::SeqCst);
    if yes {
        OPENED.notify_one();
    }
}
pub fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}
struct Service {
    out: Sender<Event>,
    signer: Option<Account>,
    signed_at: Option<SystemTime>,
    retry_restore: Option<(u64, SystemTime)>,
    current: Config,
    last_check: Option<SystemTime>,
    online: bool,
    plans: HashMap<String, Plan>,
    copies: HashMap<String, Copy>,
    tvs: Tvs,
    ready: HashMap<String, Ready>,
    seen: HashMap<String, SocketAddr>,
    found: Option<tokio::sync::mpsc::Sender<device::Seen>>,
    sought: Option<SystemTime>,
    auto: bool,
    updating: Option<String>,
    update_failed: Arc<AtomicBool>,
    notices: Notices,
    wireless: Wireless,
}

// Only the user's preference goes into the settings file, never Apple credentials.
pub fn auto_preference() -> bool {
    let Some(home) = std::env::home_dir() else {
        return false;
    };
    match std::fs::read_to_string(home.join(".exia-connect-renewal")) {
        Ok(v) => v == "on",
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}
fn save_preference(automatic: bool) -> Result<()> {
    use std::io::Write;
    let home = std::env::home_dir().context("Missing home directory.")?;
    let mut file = tempfile::NamedTempFile::new_in(&home)?;
    file.write_all(if automatic { b"on" } else { b"off" })?;
    file.persist(home.join(".exia-connect-renewal"))?;
    Ok(())
}
pub fn start(auto: bool) -> (Sender<Action>, Receiver<Event>) {
    let (submit, inbox) = async_channel::bounded(2);
    let (out, events) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("connect".into())
        .stack_size(12 * 1024 * 1024)
        .spawn(move || {
            #[cfg(not(target_os = "macos"))]
            crate::tv::start();
            let mut svc = Service {
                auto,
                signer: None,
                signed_at: None,
                retry_restore: None,
                out,
                current: Config::default(),
                last_check: None,
                online: false,
                plans: HashMap::new(),
                copies: HashMap::new(),
                tvs: Tvs::load(),
                ready: HashMap::new(),
                seen: HashMap::new(),
                found: None,
                sought: None,
                updating: None,
                update_failed: Arc::new(AtomicBool::new(false)),
                notices: Notices::load(),
                wireless: Wireless::load(),
            };
            svc.notices.started();
            release::clean();
            match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(3)
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(svc.run(inbox)),
                Err(_) => svc.send(Event::Failed(
                    "Unable to start device support. Restart Connect.".into(),
                )),
            }
        })
        .expect("Unable to start Exia Connect");
    (submit, events)
}

impl Service {
    fn send(&self, event: Event) {
        let _ = self.out.try_send(event);
    }
    fn report(&self, e: &anyhow::Error) {
        if !e.is::<account::Canceled>() {
            self.send(Event::Failed(crate::friendly::message(e)));
        }
    }
    async fn run(&mut self, inbox: Receiver<Action>) {
        let (found, mut arrivals) = tokio::sync::mpsc::channel(16);
        self.found = Some(found.clone());
        let watch = device::watch(found);
        tokio::pin!(watch);
        let mut timer = tokio::time::interval(Duration::from_secs(12));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut hunt = tokio::time::interval(Duration::from_secs(2));
        hunt.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                request=inbox.recv()=>{
                    let Ok(action)=request else {break};
                    if let Err(e)=self.handle(action).await {self.report(&e);}
                    self.send(Event::Done);
                    timer.reset();
                },
                Some(first)=arrivals.recv()=>{
                    let mut found = vec![first];
                    while let Ok(next) = arrivals.try_recv() {found.push(next);}
                    if self.last_check.is_some() {
                        self.arrived(found).await;
                    }
                },
                _=timer.tick()=>{
                    let retry=if self.online{POLL}else{Duration::from_secs(300)};
                    if self.last_check.is_none_or(|t|since(t)>=retry) {self.check().await;}
                    if self.signer.is_none() && self.retry_restore.is_some_and(|(_, t)| SystemTime::now() >= t) {
                        if let Err(e) = self.restore().await {self.report(&e);}
                        self.send(Event::Done);
                    }
                    self.scan(true).await;
                    self.ahead().await;
                    self.seek();
                }
                _=OPENED.notified()=>{
                    if self.last_check.is_some() {
                        self.scan(true).await;
                        self.seek();
                    }
                },
                _=hunt.tick(), if !self.hunted().is_empty()=>{self.hunt().await;},
                _=&mut watch=>(),
            }
        }
    }
    async fn arrived(&mut self, found: Vec<device::Seen>) {
        let mut ids = vec![];
        for (id, addr) in found {
            if let Some(addr) = addr {
                self.wireless.moved(&id, addr);
                self.seen.insert(id.clone(), addr);
            }
            ids.push(id);
        }
        if !self.hunt().await {
            let mut met = self.wireless.met();
            met.retain(|d| ids.contains(&d.id));
            self.look(true, device::directly(met).await).await;
        }
    }
    fn seek(&mut self) {
        let open = OPEN.load(Ordering::SeqCst);
        let hunted: Vec<_> = self.hunted().into_iter().map(|d| d.id).collect();
        let mut met = self.wireless.met();
        met.retain(|d| open || d.handle.is_none() || hunted.contains(&d.id));
        let wait = if open || !hunted.is_empty() { 60 } else { 900 };
        let Some(found) = self.found.clone().filter(|_| !met.is_empty()) else {
            return;
        };
        if self.sought.is_none_or(|t| since(t) >= Duration::from_secs(wait)) {
            self.sought = Some(SystemTime::now());
            tokio::spawn(device::locate(met.into_iter().map(|d| d.id).collect(), found));
        }
    }
    fn hunted(&self) -> Vec<Device> {
        if !self.auto || self.signer.is_none() {
            return vec![];
        }
        let met = self.wireless.met().into_iter();
        met.filter(|d| self.ready.contains_key(d.id()))
            .filter(|d| self.plans.get(d.id()).is_some_and(|p| p.due()))
            .collect()
    }
    async fn hunt(&mut self) -> bool {
        let hunted = self.hunted();
        let mut found = vec![];
        for d in device::directly(hunted).await {
            let d = d.wake().await;
            if let Some(r) = self.plans.get(d.id()).map(|p| p.receipt.clone()) {
                self.renew(&d, &r).await;
            }
            found.push(d);
        }
        let any = !found.is_empty();
        if any {
            self.look(true, found).await;
        }
        any
    }
    async fn ahead(&mut self) {
        let Some(bundle) = self.signer.as_ref().map(|s| s.bundle()).filter(|_| self.auto) else {
            return;
        };
        for d in self.wireless.met() {
            if !self.plans.contains_key(d.id())
                && let Some(receipt) = saved(&bundle, &d)
            {
                self.plans.insert(d.id.clone(), Plan::new(receipt));
            }
            let Some(plan) = self.plans.get(d.id()).filter(|p| p.due()) else {
                continue;
            };
            let r = plan.receipt.clone();
            if SystemTime::now() > r.expires + GIVE_UP
                || self.ready.get(d.id()).is_some_and(|v| v.fits(&r.version, &bundle))
            {
                continue;
            }
            let signed = self.sign(&d, &r.version, Some(r.expires), |_, _| ()).await;
            self.send(Event::Done);
            let Err(e) = signed else { continue };
            let failed = self.plans.get_mut(d.id()).map_or(0, |p| p.fail());
            if failed > 1 && self.online && !e.is::<account::Canceled>() {
                self.notices.failed(&d, &crate::friendly::message(&e));
            }
        }
    }
    fn reach(&self, d: &Device) -> bool {
        d.tv || d.usb() || self.wireless.on()
    }
    async fn check(&mut self) {
        let (ios, tv, mac, desktop) = tokio::join!(
            release::latest(Platform::Ios),
            release::latest(Platform::Tv),
            async {
                if cfg!(target_os = "macos") {
                    release::latest(Platform::Mac).await
                } else {
                    Ok(None)
                }
            },
            release::connect_update()
        );
        if let Ok(update) = desktop {
            self.update_connect(update);
        }
        self.last_check = Some(SystemTime::now());
        self.online = ios.is_ok();
        let ok = matches!(ios, Ok(Some(_)));
        // A 404 means the platform has no published download. Preserve the last
        // known good release only on a transient network or validation error.
        if let Ok(release) = ios {
            self.current.ios = release;
        }
        self.current.tv_missing = matches!(tv, Ok(None));
        self.current.mac_missing = matches!(mac, Ok(None));
        if let Ok(release) = tv {
            self.current.tv = release;
        }
        if let Ok(release) = mac {
            self.current.mac = release;
        }
        let available: Vec<&Release> = [self.current.ios.as_ref(), self.current.tv.as_ref()]
            .into_iter()
            .flatten()
            .collect();
        self.notices.releases(&available);
        self.send(Event::Releases(self.current.clone(), ok));
    }
    // Download a newer Connect in the background. The window applies it once nothing is running.
    fn update_connect(&mut self, update: Option<release::ConnectUpdate>) {
        if self.update_failed.swap(false, Ordering::SeqCst) {
            self.updating = None;
        }
        self.current.desktop = None;
        let Some(u) = update else {
            if self.updating.is_none() {
                crate::update::clean();
            }
            return;
        };
        if !crate::setup::running_managed() {
            self.current.desktop = Some((u.version, u.url));
            return;
        }
        if self.updating.as_deref() == Some(u.version.as_str()) {
            return;
        }
        self.updating = Some(u.version.clone());
        let out = self.out.clone();
        let failed = self.update_failed.clone();
        tokio::spawn(async move {
            match crate::update::download(&u).await {
                Ok(staged) => {
                    let _ = out.try_send(Event::UpdateReady(staged));
                }
                Err(_) => {
                    failed.store(true, Ordering::SeqCst);
                    let _ = out.try_send(Event::UpdateFailed(u.version, u.url));
                }
            }
        });
    }
    async fn copy(&mut self, d: &Device) -> Result<Option<Copy>> {
        if !d.tv {
            return self.read(d).await;
        }
        let bundle = self.signer.as_ref().map(|s| s.bundle());
        let due = self.auto
            && bundle.is_some()
            && self.plans.get(d.id()).is_some_and(|p| p.due());
        if let Some(known) = self.tvs.recall(d, bundle.as_deref(), due) {
            return known;
        }
        let found = self.read(d).await;
        self.tvs.note(d, bundle, &found);
        found
    }
    async fn read(&mut self, d: &Device) -> Result<Option<Copy>> {
        let found = match self.signer.as_ref().map(|s| s.bundle()) {
            Some(bundle) => d.installed(&bundle).await?.map(|v| (bundle, v)),
            None => d.found().await?,
        };
        let Some((bundle, version)) = found else {
            self.copies.remove(d.id());
            return Ok(None);
        };
        if let Some(copy) = self.copies.get(d.id()).filter(|c| {
            c.bundle == bundle && c.version == version && since(c.read) < FRESH
        }) {
            return Ok(Some(copy.clone()));
        }
        let expires = d.expires(&bundle).await;
        let known = expires.is_ok();
        let copy = Copy {
            bundle,
            version,
            expires: expires.unwrap_or_default(),
            known,
            read: SystemTime::now(),
        };
        if known {
            self.copies.insert(d.id.clone(), copy.clone());
        }
        Ok(Some(copy))
    }
    fn adopt(&mut self, d: &Device, copy: &Copy) {
        let Some(expires) = copy.expires else { return };
        let (v, b) = &copy.version;
        let receipt = match self.plans.get(d.id()) {
            Some(plan) if expires > plan.receipt.expires + MINUTE => {
                Some(plan.receipt.version.clone())
            }
            Some(_) => None,
            None => self
                .current
                .for_device(d)
                .filter(|r| r.version == *v && r.build == *b)
                .cloned(),
        };
        if let Some(version) = receipt {
            let receipt = Receipt {
                version,
                expires,
                here: false,
            };
            save(&copy.bundle, d, Some(&receipt));
            self.notices.forget(d);
            self.plans.insert(d.id.clone(), Plan::new(receipt));
        }
    }
    async fn scan(&mut self, background: bool) {
        let mut met = vec![];
        if OPEN.load(Ordering::SeqCst) || !background {
            met = device::directly(self.wireless.met()).await;
        }
        self.look(background, met).await;
    }
    async fn look(&mut self, background: bool, near: Vec<Device>) {
        let mut rows = vec![];
        let mut due = vec![];
        let mut renewing = vec![];
        let (untrusted, warning) = match device::list().await {
            Ok(mut found) => {
                let cable = |id: &str| found.devices.iter().any(|d| d.id == id && d.usb());
                let near: Vec<_> = near.into_iter().filter(|n| !cable(&n.id)).collect();
                found.devices.retain(|d| !near.iter().any(|n| n.id == d.id));
                found.devices.extend(near);
                for d in found.devices {
                    let d = self.straight(&d).await.hold().await;
                    let mut blocked = false;
                    let mut bundle = None;
                    let mut installed = None;
                    let mut expires = None;
                    let id = d.id();
                    if !d.pairing() {
                        match self.copy(&d).await {
                            Ok(None) => {
                                if let Some(signer) = &self.signer
                                    && (self.plans.remove(id).is_some()
                                        || self.notices.knows(&d)
                                            && saved(&signer.bundle(), &d).is_some())
                                {
                                    save(&signer.bundle(), &d, None);
                                    self.notices.forget(&d);
                                }
                                self.wireless.part(&d);
                            }
                            Ok(Some(copy)) => {
                                expires = copy.expires;
                                self.wireless.update(&d).await;
                                if !d.tv && d.handle.is_some() {
                                    self.wireless.meet(&d, self.seen.get(id).copied());
                                }
                                if self.signer.is_some() {
                                    if !self.plans.contains_key(id)
                                        && let Some(receipt) = saved(&copy.bundle, &d)
                                    {
                                        self.plans.insert(id.into(), Plan::new(receipt));
                                    }
                                    if self.plans.get(id).is_some_and(|p| {
                                        let r = &p.receipt.version;
                                        (&r.version, &r.build) != (&copy.version.0, &copy.version.1)
                                    }) {
                                        self.plans.remove(id);
                                        save(&copy.bundle, &d, None);
                                        self.notices.forget(&d);
                                    }
                                    self.adopt(&d, &copy);
                                }
                                if let Some(plan) = self.plans.get(id) {
                                    let r = &plan.receipt;
                                    expires = Some(r.expires);
                                    if r.here {
                                        self.notices.record(&d, &r.version, r.expires);
                                    }
                                    let reach = self.reach(&d);
                                    if self.auto && reach {
                                        renewing.push(notice::key(&d));
                                    }
                                    if background && self.auto && reach && plan.due() {
                                        due.push((d.clone(), r.clone()));
                                    }
                                }
                                bundle = Some(copy.bundle);
                                installed = Some(copy.version);
                            }
                            Err(_) => blocked = true,
                        }
                    }
                    d.leave().await;
                    rows.push(Row {
                        device: d.rest(),
                        bundle,
                        installed,
                        expires,
                        blocked,
                    });
                }
                (found.locked, None)
            }
            Err(e) => (false, Some(e.to_string())),
        };
        self.send(Event::Devices(rows, self.notices.away(), untrusted, warning));
        self.notices
            .due(&renewing, self.auto && self.signer.is_some(), self.wireless.on());
        for (d, r) in due {
            self.copies.remove(d.id());
            if let Ok(Some(copy)) = self.copy(&d).await
                && copy.expires.is_some_and(|t| t > r.expires + MINUTE)
            {
                self.adopt(&d, &copy);
                continue;
            }
            self.renew(&d, &r).await;
        }
    }
    async fn renew(&mut self, d: &Device, r: &Receipt) {
        let result = self.install(d, &r.version, Some(r.expires)).await;
        if let Err(e) = result.or_else(|e| e.downcast::<Changed>().map(|_| ())) {
            let away = e.is::<Away>() && d.wireless();
            if let Some(plan) = self.plans.get_mut(d.id()) {
                if away {
                    plan.missed += 1;
                    plan.wait(30 * (1 << plan.missed.min(5)) - 60);
                } else {
                    plan.fail();
                }
            }
            if !away && !e.is::<account::Canceled>() {
                let reason = crate::friendly::message(&e);
                self.notices.failed(d, &reason);
                self.send(Event::Failed(format!("{} couldn’t renew. {reason}", d.name)));
            }
        }
        self.send(Event::Done);
    }
    async fn login(&self, email: String, password: Zeroizing<String>) -> Result<Account> {
        let tx = self.out.clone();
        let attempt = tokio::time::timeout(
            Duration::from_secs(240),
            Account::login(email, password, move |options, reply| {
                let _ = tx.try_send(Event::Challenge(options, reply));
            }),
        );
        tokio::select! {
            result = attempt => result.context("Sign-in timed out.")?,
            _ = STOP_SIGN_IN.notified() => Err(account::Canceled.into()),
        }
    }
    async fn sign_in(
        &mut self,
        email: String,
        password: Zeroizing<String>,
        team: Option<String>,
    ) -> Result<bool> {
        let account = self.login(email.clone(), password.clone()).await?;
        Ok(self.signed_in(account, email, password, team).await)
    }
    async fn signed_in(
        &mut self,
        mut account: Account,
        email: String,
        password: Zeroizing<String>,
        team: Option<String>,
    ) -> bool {
        let kept = team
            .as_deref()
            .into_iter()
            .chain(self.copies.values().filter_map(|c| team_of(&c.bundle)))
            .any(|id| account.select_team(id));
        let teams = account.teams();
        let choose = teams.len() > 1 && !kept;
        if !account::save_sign_in(&email, &password, Some(account.team_id())) {
            self.send(Event::Message(
                "Signed in for this session only. Your system credential store is unavailable."
                    .into(),
            ));
        }
        self.send(Event::Signing(teams, account.team_index(), choose));
        self.signer = Some(account);
        self.signed_at = Some(SystemTime::now());
        self.retry_restore = None;
        self.plans.clear();
        self.scan(false).await;
        choose
    }
    async fn restore(&mut self) -> Result<()> {
        let Some(saved) = account::saved_sign_in() else {
            self.retry_restore = None;
            return Ok(());
        };
        let resumed =
            tokio::time::timeout(Duration::from_secs(45), Account::resume(&saved.email)).await;
        if let Ok(Some(account)) = resumed {
            self.signed_in(account, saved.email, saved.password, saved.team)
                .await;
            return Ok(());
        }
        if let Err(e) = self.sign_in(saved.email, saved.password, saved.team).await {
            let tries = self.retry_restore.take().map_or(0, |(n, _)| n);
            if !e.is::<account::Canceled>() {
                // Without a connection the sign-in wasn't refused, so it doesn't use up a try.
                self.check().await;
                let (tries, wait) = if self.online { (tries + 1, 900 * (tries + 1)) } else { (tries, 300) };
                self.retry_restore =
                    (tries < 4).then(|| (tries, SystemTime::now() + Duration::from_secs(wait)));
            }
            return Err(e);
        }
        Ok(())
    }
    // Every sign-in is one Apple can refuse, so sign in again only once the session has ended.
    async fn freshen(&mut self, d: &Device) -> Result<()> {
        if self.signed_at.is_some_and(|t| since(t) < FRESH) {
            return Ok(());
        }
        let Some(current) = self.signer.as_mut() else {
            return Ok(());
        };
        if tokio::time::timeout(Duration::from_secs(30), current.alive()).await == Ok(true) {
            self.signed_at = Some(SystemTime::now());
            return Ok(());
        }
        let Some(saved) =
            account::saved_sign_in().filter(|s| s.email.eq_ignore_ascii_case(current.email()))
        else {
            return Ok(());
        };
        let team = current.team_id().to_owned();
        self.send(Event::Progress(d.id.clone(), "Signing In".into(), None));
        match self.login(saved.email, saved.password).await {
            Ok(mut account) => {
                if account.select_team(&team) {
                    self.signer = Some(account);
                    self.signed_at = Some(SystemTime::now());
                }
                Ok(())
            }
            Err(e) if e.is::<account::Canceled>() => Err(e),
            Err(_) => Ok(()),
        }
    }
    async fn install(
        &mut self,
        d: &Device,
        r: &Release,
        renewing: Option<SystemTime>,
    ) -> Result<()> {
        let result = self.put(d, r, renewing).await;
        match &result {
            Ok(expires) => self.send(Event::Installed(
                d.id.clone(),
                (r.version.clone(), r.build.clone()),
                *expires,
            )),
            Err(e) if e.is::<account::Canceled>() => (),
            Err(e) if e.is::<Away>() && d.wireless() && renewing.is_some() => (),
            Err(e) if e.is::<Changed>() && renewing.is_some() => (),
            Err(_) => self.send(Event::Attention(d.id.clone())),
        }
        result.map(|_| ())
    }
    async fn put(
        &mut self,
        d: &Device,
        r: &Release,
        renewing: Option<SystemTime>,
    ) -> Result<SystemTime> {
        ensure!(
            renewing.is_some() || self.current.for_device(d) == Some(r),
            "Release changed. Check again."
        );
        let out = self.out.clone();
        let progress = |title: &'static str, transfer| {
            let _ = out.try_send(Event::Progress(d.id.clone(), title.into(), transfer));
        };
        let mut device = self.straight(d).await.wake().await;
        let bundle = self.signer.as_ref().context("Sign in to continue.")?.bundle();
        self.ready.retain(|_, v| v.fresh());
        if !self.ready.get(d.id()).is_some_and(|v| v.fits(r, &bundle)) {
            self.sign(d, r, renewing, progress).await?;
            if !d.wireless() || !device.answers().await {
                if renewing.is_none() {
                    progress("Finding It", None);
                }
                device = self.back(d, renewing.is_some()).await.ok_or(Away)?.wake().await;
            }
        }
        let ready = &self.ready[d.id()];
        let result = installer::deliver(&device, ready, renewing.is_some(), progress).await;
        device.leave().await;
        if result.is_err() && device.wireless() && !device.answers().await {
            return Err(Away.into());
        }
        self.ready.remove(d.id());
        let expires = result?;
        if d.tv {
            let copy = Copy {
                bundle: bundle.clone(),
                version: (r.version.clone(), r.build.clone()),
                expires: Some(expires),
                known: true,
                read: SystemTime::now(),
            };
            self.tvs.note(d, Some(bundle.clone()), &Ok(Some(copy)));
        }
        let receipt = Receipt {
            version: r.clone(),
            expires,
            here: true,
        };
        self.copies.remove(d.id());
        let persisted = save(&bundle, d, Some(&receipt));
        self.notices.record(d, r, expires);
        self.plans.insert(d.id.clone(), Plan::new(receipt));
        if !persisted {
            self.send(Event::Message(
                "Installed. Renewal history is available for this session only.".into(),
            ));
        }
        Ok(expires)
    }
    async fn sign(
        &mut self,
        d: &Device,
        r: &Release,
        renewing: Option<SystemTime>,
        progress: impl Fn(&'static str, Option<Transfer>),
    ) -> Result<()> {
        self.freshen(d).await?;
        let signer = self.signer.as_mut().context("Sign in to continue.")?;
        let ready = installer::prepare(d, r, signer, renewing, progress).await?;
        self.ready.insert(d.id.clone(), ready);
        Ok(())
    }
    async fn straight(&self, d: &Device) -> Device {
        let addr = self.seen.get(d.id()).filter(|_| d.wireless() && !d.direct());
        let Some(addr) = addr else { return d.clone() };
        let found = device::directly(vec![d.at(*addr)]).await.pop();
        found.unwrap_or_else(|| d.clone())
    }
    async fn back(&self, d: &Device, once: bool) -> Option<Device> {
        for _ in 0..if once || !d.wireless() { 1 } else { 30 } {
            if let Ok(device) = device::reacquire(d).await {
                return Some(self.straight(&device).await);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        None
    }
    async fn handle(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Refresh => {
                self.copies.clear();
                self.tvs.forget();
                self.check().await;
                self.scan(false).await;
            }
            Action::Check => {
                self.copies.clear();
                self.check().await;
                self.scan(false).await;
            }
            Action::Restore => {
                // Know the releases first, or every device reads as a failed check until the next one.
                if self.last_check.is_none() {
                    self.check().await;
                }
                self.restore().await?
            }
            Action::Login(email, password, pending) => {
                let shown = pending.as_ref().and_then(|p| p.bundle.clone());
                let team = shown
                    .as_deref()
                    .and_then(team_of)
                    .map(str::to_owned)
                    .or_else(|| {
                        account::saved_sign_in()
                            .filter(|s| s.email.eq_ignore_ascii_case(&email))
                            .and_then(|s| s.team)
                    });
                let choose = self.sign_in(email, password, team).await?;
                if let Some(p) = pending
                    && (!choose || shown.is_some())
                {
                    let bundle = self.signer.as_ref().unwrap().bundle();
                    // The first click authorizes what its button said, never a silent app update.
                    let agreed = match &shown {
                        Some(b) => {
                            ensure!(
                                *b == bundle,
                                "Exia on {} was installed with another Apple Account. Sign in with that one to update it.",
                                p.device.name
                            );
                            true
                        }
                        None => p.device.installed(&bundle).await?.is_none(),
                    };
                    if agreed {
                        self.install(&p.device, &p.release, None).await?;
                        self.scan(false).await;
                    }
                }
            }
            Action::SignOut => {
                self.signer = None;
                self.signed_at = None;
                self.retry_restore = None;
                self.plans.clear();
                self.ready.clear();
                self.send(Event::Signing(vec![], 0, false));
                self.scan(false).await;
                ensure!(
                    account::forget_sign_in(),
                    "Signed out. Unlock your system credential store to delete the saved sign-in."
                );
            }
            Action::Team(i) => {
                if let Some(account) = &mut self.signer {
                    account.select(i)?;
                    if let Some(saved) = account::saved_sign_in()
                        .filter(|s| s.email.eq_ignore_ascii_case(account.email()))
                    {
                        account::save_sign_in(
                            &saved.email,
                            &saved.password,
                            Some(account.team_id()),
                        );
                    }
                    let teams = account.teams();
                    self.plans.clear();
                    self.send(Event::Signing(teams, i, false));
                    self.scan(false).await;
                }
            }
            Action::Auto(enable) => {
                self.auto = enable;
                self.ready.clear();
                save_preference(enable).context("Auto-renew changed for this session only.")?;
            }
            Action::Wireless(enable) => {
                let saved = self.wireless.set(enable);
                self.scan(false).await;
                ensure!(saved, "Renew over Wi-Fi changed for this session only.");
            }
            Action::Install(d, r) => {
                self.install(&d, &r, None).await?;
                self.scan(false).await;
            }
            // One device after another, only where Exia is already installed.
            Action::UpdateAll(batch) => {
                let mut failed = vec![];
                for (d, r) in batch {
                    let Some(bundle) = self.signer.as_ref().map(|s| s.bundle()) else {
                        anyhow::bail!("Sign in to continue.");
                    };
                    if !matches!(d.installed(&bundle).await, Ok(Some(_))) {
                        continue;
                    }
                    if let Err(e) = self.install(&d, &r, None).await {
                        if e.is::<account::Canceled>() {
                            break;
                        }
                        failed.push(format!(
                            "{} couldn’t update. {}",
                            d.name,
                            crate::friendly::message(&e)
                        ));
                    }
                }
                self.scan(false).await;
                if !failed.is_empty() {
                    anyhow::bail!(failed.join(" "));
                }
            }
            Action::Pair(d) => {
                let tx = self.out.clone();
                let name = d.name.clone();
                let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let flag = canceled.clone();
                let result = crate::tv::pair(&d, move || {
                    let (reply, answer) = tokio::sync::oneshot::channel();
                    let _ = tx.try_send(Event::PairCode(name.clone(), reply));
                    let flag = flag.clone();
                    async move {
                        let code = answer.await.ok().flatten();
                        flag.store(code.is_none(), std::sync::atomic::Ordering::Relaxed);
                        code.unwrap_or_default()
                    }
                })
                .await;
                if !canceled.load(std::sync::atomic::Ordering::Relaxed) {
                    result?;
                    self.send(Event::Message(format!("Paired with {}", d.name)));
                }
                self.scan(false).await;
            }
            #[cfg(target_os = "macos")]
            Action::DownloadMac(r) => {
                let path = release::save_mac(&r, |n| {
                    self.send(Event::Progress(
                        "mac".into(),
                        "Downloading".into(),
                        Some(n),
                    ))
                })
                .await?;
                std::process::Command::new("/usr/bin/open")
                    .arg("-R")
                    .arg(path)
                    .spawn()?;
                self.send(Event::Message("Saved to Downloads".into()));
            }
        }
        Ok(())
    }
}
