use crate::{
    account::Challenge,
    device::Device,
    notice::{self, Known},
    panel::{self, Paint, column, icon, row, spinner, state, tick, white},
    release::{Release, Transfer},
    service::{self, Action, Config, Event, PairReply, Pending, Row},
};
use gpui_kit::{
    assets::IconName,
    component::{
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    prelude::*,
    *,
};
use isideload::auth::apple_account::{TwoFactorCallbackParams, TwoFactorCallbackResponse as Reply};
use std::{
    cmp::Ordering,
    collections::{HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Devices,
    Settings,
    Add,
    Teams,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Email,
    Password,
    Panel,
}
enum Job {
    Install(Device, Release, bool),
    Pair(Device),
    All,
    Auto(bool),
    Wireless(bool),
    #[cfg(target_os = "macos")]
    Mac(Release),
}
#[derive(Clone, PartialEq, Eq)]
enum State {
    Pair,
    Checking,
    Missing,
    Unknown,
    Locked,
    Old(String),
    Install,
    Update,
    Renew,
    Current,
}

pub struct View {
    send: async_channel::Sender<Action>,
    _listener: Task<()>,
    icon: Arc<Image>,
    logo: Arc<Image>,
    panel: FocusHandle,
    page: Page,
    came: Page,
    focus: Option<Focus>,
    rows: Vec<Row>,
    disconnected: Vec<Row>,
    known: Vec<Known>,
    untrusted: bool,
    looking: bool,
    needs_attention: HashSet<String>,
    queue: VecDeque<(String, Job)>,
    pending: Option<Pending>,
    resume: Option<Pending>,
    details: bool,
    releases: Config,
    checked: bool,
    last_check: Option<SystemTime>,
    auto_check: Option<SystemTime>,
    offline: bool,
    account: bool,
    // Apple asked for a code on its own, during a renewal or a saved sign-in.
    prompted: bool,
    verifying: bool,
    restoring: bool,
    digits: String,
    teams: Vec<String>,
    team: usize,
    fields: Option<Fields>,
    challenge: Option<(TwoFactorCallbackParams, Challenge)>,
    pair: Option<(String, PairReply)>,
    working: bool,
    progress: Option<(String, String, Option<Transfer>)>,
    finished: Option<(String, Instant)>,
    error: Option<String>,
    warning: Option<String>,
    message: Option<String>,
    auto: bool,
    wifi: bool,
    login: bool,
    notify: bool,
    batch: Option<Vec<String>>,
    ready: Option<crate::update::Staged>,
    update_fallback: Option<(String, String)>,
    tray: bool,
    height: std::rc::Rc<std::cell::Cell<f32>>,
}

struct Fields {
    email: Entity<InputState>,
    password: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

struct Shell {
    view: Entity<View>,
    window: Option<AnyWindowHandle>,
    closed: Option<Instant>,
}
impl Global for Shell {}

const STALE: Duration = Duration::from_secs(15 * 60);
const SHOWN: Duration = Duration::from_secs(4);

impl View {
    fn new(tray: bool, cx: &mut Context<Self>) -> Self {
        let auto = service::auto_preference();
        let notify = notice::preference();
        if notify {
            notice::setup(true);
        }
        let remembered = crate::account::saved_sign_in().is_some();
        let (send, events) = service::start(auto);
        let listener = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let done = matches!(event, Event::Done);
                if this
                    .update(cx, |v, cx| {
                        v.receive(event, cx);
                        v.apply_update(cx);
                        if done {
                            v.advance(cx);
                        }
                        // Installs and renewals in the tray leave large buffers behind. Return them.
                        if done && cx.try_global::<Shell>().is_some_and(|s| s.window.is_none()) {
                            crate::tray::release_memory();
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            send,
            _listener: listener,
            icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!(env!("OUT_DIR"), "/mark.png")).to_vec(),
            )),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!(concat!(env!("OUT_DIR"), "/logo.png")).to_vec(),
            )),
            panel: cx.focus_handle(),
            page: Page::Devices,
            came: Page::Devices,
            focus: None,
            rows: vec![],
            disconnected: vec![],
            known: vec![],
            untrusted: false,
            looking: true,
            needs_attention: HashSet::new(),
            queue: VecDeque::new(),
            pending: None,
            resume: None,
            details: false,
            releases: Config::default(),
            checked: false,
            last_check: None,
            auto_check: Some(SystemTime::now()),
            offline: false,
            account: false,
            prompted: false,
            verifying: false,
            restoring: false,
            digits: String::new(),
            teams: vec![],
            team: 0,
            fields: None,
            challenge: None,
            pair: None,
            working: false,
            progress: None,
            finished: None,
            error: None,
            warning: None,
            message: None,
            auto,
            wifi: crate::wireless::preference(),
            login: crate::startup::on(),
            notify,
            batch: None,
            ready: None,
            update_fallback: None,
            tray,
            height: Default::default(),
        };
        if remembered {
            view.working = view.send.try_send(Action::Restore).is_ok();
            view.restoring = view.working;
        }
        view
    }
    fn input(&self) -> &Fields {
        self.fields.as_ref().expect("Fields exist while a window is open")
    }
    // Build the text fields for a new window, keeping anything typed before it closed.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = |f: &Entity<InputState>, cx: &App| f.read(cx).value().to_string();
        let old = self.fields.take();
        let email = match &old {
            Some(f) => text(&f.email, cx),
            None => crate::account::saved_sign_in()
                .map(|s| s.email)
                .unwrap_or_default(),
        };
        let password = Zeroizing::new(old.as_ref().map(|f| text(&f.password, cx)).unwrap_or_default());
        drop(old);
        let mut field = |hint: &'static str, secure: bool, value: String| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .masked(secure)
                    .default_value(value)
            })
        };
        let email = field("Email", false, email);
        let password = field("Password", true, password.to_string());
        let mut active = false;
        let subscriptions = vec![
            // Notification permission can change in System Settings while Connect is away.
            cx.observe_window_activation(window, move |v, w, cx| {
                if w.is_window_active() {
                    active = true;
                    v.login = crate::startup::on();
                    v.check_if_stale();
                } else if active && v.tray && !v.stays() {
                    w.defer(cx, |w, cx| retire(w, cx));
                }
                cx.notify();
            }),
            cx.subscribe_in(&email, window, |v, _, e: &InputEvent, w, cx| match e {
                InputEvent::PressEnter { .. } if v.input().password.read(cx).value().is_empty() => {
                    v.input().password.update(cx, |s, cx| s.focus(w, cx));
                }
                InputEvent::PressEnter { .. } => v.sign_in(w, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&password, window, |v, _, e: &InputEvent, w, cx| match e {
                InputEvent::PressEnter { .. } => v.sign_in(w, cx),
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            }),
        ];
        self.fields = Some(Fields {
            email,
            password,
            _subscriptions: subscriptions,
        });
        self.height.set(0.);
        if self.focus.is_none() {
            self.focus = Some(if self.signing_in() { Focus::Password } else { Focus::Panel });
        }
        let tray = self.tray;
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if tray {
                retire(window, cx);
                return false;
            }
            let close = weak
                .upgrade()
                .is_none_or(|view| view.read(cx).progress.is_none());
            if close {
                cx.quit();
            }
            close
        });
    }
    fn receive(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Devices(rows, known, untrusted, warning) => {
                self.warning = warning;
                self.untrusted = untrusted;
                self.known = known;
                self.disconnected.append(&mut self.rows);
                // A TV on its pairing screen gets its real identity once it's paired.
                self.disconnected.retain(|old| {
                    !old.device.pairing()
                        && old.installed.is_some()
                        && !rows.iter().any(|r| r.device.id() == old.device.id())
                });
                self.rows = rows;
                self.looking = false;
            }
            Event::Releases(releases, ok) => {
                self.offline = !ok;
                self.releases = releases;
                self.checked = true;
                if ok {
                    self.last_check = Some(SystemTime::now());
                }
            }
            Event::Signing(teams, index, choose) => {
                self.disconnected.clear();
                self.looking = self.rows.is_empty();
                self.needs_attention.clear();
                self.error = None;
                self.account = false;
                self.prompted = false;
                self.verifying = false;
                self.restoring = false;
                self.teams = teams;
                self.team = index;
                let pending = self.pending.take();
                if choose {
                    self.resume = pending.filter(|p| p.bundle.is_none());
                    self.go(Page::Teams, Page::Devices);
                } else if self.page == Page::Teams {
                    self.page = self.came;
                }
            }
            Event::Challenge(options, reply) => {
                self.prompted |= !self.account;
                self.account = true;
                self.verifying = false;
                self.digits.clear();
                self.error = options
                    .last_error
                    .is_some()
                    .then(|| "That code didn’t work. Try the newest one.".into());
                self.focus = Some(Focus::Panel);
                self.challenge = Some((options, reply));
            }
            Event::PairCode(name, reply) => {
                self.digits.clear();
                self.focus = Some(Focus::Panel);
                self.pair = Some((name, reply));
            }
            Event::Progress(id, text, n) => {
                if self.needs_attention.remove(&id) {
                    self.error = None;
                }
                self.dismiss_prompt();
                crate::tray::busy(true);
                self.finished = None;
                self.working = true;
                self.progress = Some((id, text, n));
            }
            // Update All goes on with the next device. Show this one as finished right away.
            Event::Installed(id, build, expires) => {
                if let Some(row) = self.rows.iter_mut().find(|r| r.device.id() == id) {
                    row.installed = Some(build);
                    row.expires = Some(expires);
                }
                self.finish(id, cx);
            }
            Event::Attention(id) => {
                self.needs_attention.insert(id);
            }
            Event::Message(m) => self.message = Some(m),
            Event::Failed(e) => {
                self.error = Some(e);
                if self.signing_in() {
                    self.focus = Some(Focus::Password);
                }
            }
            Event::Done => {
                crate::tray::busy(false);
                if self.error.is_none() && self.progress.as_ref().is_some_and(|p| p.0 == "mac") {
                    self.finish("mac".into(), cx);
                }
                self.working = false;
                self.restoring = false;
                self.verifying = false;
                self.progress = None;
                self.batch = None;
                self.challenge = None;
                self.pair = None;
                self.dismiss_prompt();
            }
            Event::UpdateReady(staged) => {
                self.update_fallback = None;
                self.ready = Some(staged);
            }
            Event::UpdateFailed(version, url) => self.update_fallback = Some((version, url)),
        }
        self.refresh_tray();
    }
    fn finish(&mut self, id: String, cx: &mut Context<Self>) {
        self.finished = Some((id, Instant::now()));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN).await;
            let _ = this.update(cx, |v, cx| {
                if v.finished.as_ref().is_some_and(|f| f.1.elapsed() >= SHOWN) {
                    v.finished = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    // Return to the devices once a code Apple asked for on its own is answered or timed out.
    fn dismiss_prompt(&mut self) {
        if std::mem::take(&mut self.prompted) {
            self.account = false;
        }
    }
    fn signing_in(&self) -> bool {
        self.account && self.challenge.is_none() && !self.verifying
    }
    fn stays(&self) -> bool {
        self.account || self.pair.is_some() || (self.page == Page::Teams && self.resume.is_some())
    }
    fn go(&mut self, page: Page, came: Page) {
        self.page = page;
        self.came = came;
        self.focus = Some(Focus::Panel);
    }
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pair.is_some() {
            self.answer_tv(None, cx);
        } else if self.account {
            self.leave_account(window, cx);
        } else if self.page == Page::Devices {
            window.defer(cx, |w, cx| retire(w, cx));
        } else {
            self.resume = None;
            self.go(self.came, Page::Devices);
        }
        self.message = None;
        self.error = None;
        cx.notify();
    }
    // Replace Connect only between tasks, never during an install, a renewal or a sign-in.
    fn apply_update(&mut self, cx: &mut Context<Self>) {
        if self.working
            || self.progress.is_some()
            || self.finished.is_some()
            || self.account
            || self.pending.is_some()
            || self.resume.is_some()
            || !self.queue.is_empty()
            || self.challenge.is_some()
        {
            return;
        }
        let Some(staged) = self.ready.take() else {
            return;
        };
        match crate::update::launch(&staged, !window_visible(cx)) {
            Ok(()) => cx.quit(),
            Err(_) => {
                let url = format!(
                    "https://github.com/tronschell/exia-connect/releases/tag/v{}",
                    staged.version
                );
                self.update_fallback = Some((staged.version, url));
            }
        }
    }
    fn check_if_stale(&mut self) {
        let stale = |t: Option<SystemTime>| t.is_none_or(|t| service::since(t) >= STALE);
        if self.working || !stale(self.last_check) || !stale(self.auto_check) {
            return;
        }
        self.auto_check = Some(SystemTime::now());
        if self.send.try_send(Action::Check).is_ok() {
            self.working = true;
        }
    }
    fn submit(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        self.message = None;
        self.error = None;
        if self.send.try_send(action).is_ok() {
            self.working = true;
        } else {
            self.error = Some("Device support stopped. Reopen Connect.".into());
        }
        cx.notify();
    }
    fn ask(&mut self, id: &str, job: Job, cx: &mut Context<Self>) {
        if self.working {
            self.queue.retain(|(i, _)| i != id);
            self.queue.push_back((id.to_owned(), job));
            cx.notify();
        } else {
            self.start(job, cx);
        }
    }
    fn waits(&self, id: &str) -> bool {
        self.queue.iter().any(|(i, _)| i == id)
    }
    fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        match job {
            Job::Install(d, r, _) => self.install(d, r, cx),
            Job::Pair(d) => self.submit(Action::Pair(d), cx),
            Job::All => self.update_all(cx),
            Job::Auto(on) => self.submit(Action::Auto(on), cx),
            Job::Wireless(on) => self.submit(Action::Wireless(on), cx),
            #[cfg(target_os = "macos")]
            Job::Mac(r) => self.submit(Action::DownloadMac(r), cx),
        }
    }
    fn advance(&mut self, cx: &mut Context<Self>) {
        while !self.working && !self.account {
            let Some((id, job)) = self.queue.pop_front() else {
                return;
            };
            if let Job::Install(_, _, fresh) = &job {
                let now = self.rows.iter().find(|r| r.device.id() == id).map(|r| self.state(r));
                let wanted = match now {
                    Some(State::Install) => true,
                    Some(State::Update | State::Renew) => !fresh,
                    _ => false,
                };
                if !wanted {
                    continue;
                }
            }
            let error = self.error.take();
            self.start(job, cx);
            self.error = self.error.take().or(error);
        }
    }
    fn install(&mut self, d: Device, r: Release, cx: &mut Context<Self>) {
        self.error = None;
        self.message = None;
        if !self.teams.is_empty() {
            self.submit(Action::Install(d, r), cx);
            return;
        }
        let entry = self.rows.iter().find(|e| e.device.id() == d.id());
        let verb = match entry.map(|e| self.state(e)) {
            Some(State::Update) => "Update",
            Some(State::Renew) => "Renew",
            _ => "Install",
        };
        self.pending = Some(Pending {
            bundle: entry.and_then(|e| e.bundle.clone()),
            device: d,
            release: r,
            verb,
        });
        self.open_account(cx);
    }
    fn open_account(&mut self, cx: &mut Context<Self>) {
        self.account = true;
        self.details = false;
        self.error = None;
        let known = self
            .fields
            .as_ref()
            .is_some_and(|f| !f.email.read(cx).value().is_empty());
        self.focus = Some(if known { Focus::Password } else { Focus::Email });
        cx.notify();
    }
    fn leave_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input()
            .password
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.digits.clear();
        if self.challenge.is_some() {
            self.answer(Reply::Abort, cx);
        } else if self.working {
            service::stop_sign_in();
        }
        self.account = false;
        self.prompted = false;
        self.verifying = false;
        self.pending = None;
        self.queue.clear();
        self.focus = Some(Focus::Panel);
    }
    // Connected devices that already run Exia and need an Update or a Renew.
    fn batch(&self) -> Vec<(Device, Release)> {
        if self.teams.is_empty() {
            return vec![];
        }
        self.rows
            .iter()
            .filter(|e| self.due(e))
            .filter_map(|e| Some((e.device.clone(), self.releases.for_device(&e.device)?.clone())))
            .collect()
    }
    fn due(&self, entry: &Row) -> bool {
        match self.state(entry) {
            State::Update => true,
            State::Renew => entry.installed.is_some() && days(entry).is_none_or(|n| n <= service::renew_days(entry.device.tv).into()),
            _ => false,
        }
    }
    fn update_all(&mut self, cx: &mut Context<Self>) {
        let batch = self.batch();
        if batch.len() < 2 {
            return;
        }
        if self.working {
            self.ask("all", Job::All, cx);
            return;
        }
        let ids = batch.iter().map(|(d, _)| d.id().to_owned()).collect();
        self.submit(Action::UpdateAll(batch), cx);
        if self.working {
            self.batch = Some(ids);
        }
        self.refresh_tray();
    }
    fn set_notify(&mut self, on: bool, cx: &mut Context<Self>) {
        self.notify = on;
        if !notice::set_preference(on) {
            self.error = Some("Notifications changed for this session only.".into());
        }
        if on {
            notice::setup(true);
        }
        cx.notify();
    }
    fn answer_tv(&mut self, code: Option<String>, cx: &mut Context<Self>) {
        if let Some((_, reply)) = self.pair.take() {
            let _ = reply.send(code);
        }
        self.digits.clear();
        self.error = None;
        cx.notify();
    }
    fn answer(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if let Some((_, tx)) = self.challenge.take() {
            let _ = tx.send(reply);
        }
        self.error = None;
        cx.notify();
    }
    fn submit_code(&mut self, cx: &mut Context<Self>) {
        if self.pair.is_some() {
            if self.digits.len() >= 4 {
                let code = std::mem::take(&mut self.digits);
                self.answer_tv(Some(code), cx);
            }
        } else if self.challenge.is_some() && self.digits.len() == 6 {
            let code = self.digits.clone();
            self.verifying = true;
            self.answer(Reply::SubmitCode(code), cx);
        }
    }
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.key == "escape" {
            self.back(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.pair.is_none() && self.challenge.is_none() {
            return;
        }
        let command = key.modifiers.platform || key.modifiers.control;
        let typed = match key.key.as_str() {
            "backspace" => {
                self.digits.pop();
                String::new()
            }
            "enter" => {
                self.submit_code(cx);
                return;
            }
            "v" if command => cx
                .read_from_clipboard()
                .and_then(|c| c.text())
                .unwrap_or_default(),
            _ if command => return,
            other => key.key_char.clone().unwrap_or_else(|| other.to_owned()),
        };
        let digits: Vec<char> = typed.chars().filter(char::is_ascii_digit).collect();
        if key.key != "backspace" && digits.is_empty() {
            return;
        }
        let room = 6 - self.digits.len();
        self.digits.extend(digits.into_iter().take(room));
        if self.digits.len() == 6 {
            self.submit_code(cx);
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.input().email.read(cx).value().trim().to_owned();
        let password = Zeroizing::new(self.input().password.read(cx).value().to_string());
        if self.working {
            return;
        }
        if email.is_empty() || password.is_empty() {
            self.focus = Some(if email.is_empty() { Focus::Email } else { Focus::Password });
            cx.notify();
            return;
        }
        self.input()
            .password
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.submit(Action::Login(email, password, self.pending.clone()), cx);
    }
    fn state(&self, entry: &Row) -> State {
        let d = &entry.device;
        if d.pairing() {
            return State::Pair;
        }
        if entry.blocked {
            return State::Locked;
        }
        let Some(release) = self.releases.for_device(d) else {
            return if !self.checked {
                State::Checking
            } else if d.tv && self.releases.tv_missing {
                State::Missing
            } else {
                State::Unknown
            };
        };
        if !release.supports(&d.os) {
            let major = release.min_os.split('.').next().unwrap_or_default();
            return State::Old(format!("Needs {} {major}", system(d)));
        }
        let Some((v, b)) = entry.installed.as_ref() else {
            return State::Install;
        };
        match release.compare(v, b) {
            Ok(Ordering::Greater) => State::Update,
            Ok(Ordering::Equal) if !self.auto || days(entry).is_none_or(|n| n <= service::renew_days(entry.device.tv).into()) => State::Renew,
            Ok(_) => State::Current,
            Err(_) => State::Unknown,
        }
    }
    fn refresh_tray(&self) {
        crate::tray::update_all(!self.working && self.batch().len() >= 2);
    }
    fn device(&self, i: usize, item: &Row, cx: &mut Context<Self>) -> Div {
        let d = &item.device;
        let status = self.state(item);
        let release = self.releases.for_device(d);
        let mut parts = vec![];
        if let Some((v, _)) = &item.installed {
            parts.push(v.clone());
            parts.extend(days(item).map(remaining));
        } else if let (State::Install, Some(r)) = (&status, release) {
            parts = offer(r);
        } else if let State::Old(_) = status {
            parts.push(format!("{} {}", system(d), d.os));
        }
        let line = panel::entry(
            panel::circle(icon(symbol(d.tv, d.ipad), 21.), false, 42.),
            d.name.clone(),
            parts,
            0.72,
        );
        let later = self.batch.as_ref().is_some_and(|ids| {
            let at = |id: &str| ids.iter().position(|i| i == id);
            let now = self.progress.as_ref().and_then(|p| at(&p.0));
            at(d.id()).is_some_and(|n| now.is_none_or(|now| n > now))
        });
        if self.waits(d.id()) || later {
            return line.child(state("Next"));
        }
        let (label, paint) = match &status {
            State::Pair => ("Pair", Paint::White),
            State::Install => ("Install", Paint::White),
            State::Update => ("Update", Paint::Yellow),
            State::Renew if days(item) == Some(0) => ("Renew", Paint::Yellow),
            State::Renew => ("Renew", Paint::White),
            State::Current => return line.child(tick()),
            State::Missing => return line.child(state("Not Out Yet")),
            State::Locked if d.tv => return line.child(state("Wake It")),
            State::Locked => return line.child(state("Unlock It")),
            State::Old(text) => return line.child(state(text.clone())),
            State::Checking | State::Unknown => return line,
        };
        let (label, paint) = match self.needs_attention.contains(d.id()) {
            true => ("Try Again", Paint::White),
            false => (label, paint),
        };
        let dest = d.clone();
        let release = release.cloned();
        line.child(
            panel::button(("device", i), label, paint, cx)
                .accessibility_label(format!("{label} on {}", d.name))
                .on_click(cx.listener(move |v, _, _, cx| {
                    let id = dest.id().to_owned();
                    let job = match &release {
                        _ if dest.pairing() => Job::Pair(dest.clone()),
                        Some(r) => Job::Install(dest.clone(), r.clone(), false),
                        None => return,
                    };
                    v.ask(&id, job, cx);
                })),
        )
    }
    fn away(&self) -> Vec<Div> {
        if self.teams.is_empty() && !self.restoring {
            return vec![];
        }
        let line = |tv: bool, ipad: bool, name: &str, version: &str, left: Option<u64>| {
            let mut parts = vec![version.to_owned()];
            parts.extend(left.map(remaining));
            panel::entry(
                panel::circle(icon(symbol(tv, ipad), 21.), false, 42.),
                name.to_owned(),
                parts,
                0.72,
            )
            .child(state(if tv { "Wake It" } else { "Plug It In" }))
        };
        let here: Vec<String> = self
            .rows
            .iter()
            .chain(&self.disconnected)
            .map(|r| notice::key(&r.device))
            .collect();
        self.disconnected
            .iter()
            .filter_map(|r| {
                let d = &r.device;
                let (version, _) = r.installed.as_ref()?;
                Some(line(d.tv, d.ipad, &d.name, version, days(r)))
            })
            .chain(
                self.known
                    .iter()
                    .filter(|k| !here.contains(&k.key))
                    .map(|k| line(k.tv, k.ipad, &k.name, &k.version, Some(k.days()))),
            )
            .collect()
    }
    fn hero(&self) -> Option<(String, Div)> {
        let named = |id: &str| {
            if id == "mac" {
                return Some((IconName::Monitor, "Exia for Mac".to_owned()));
            }
            let d = &self.rows.iter().find(|r| r.device.id() == id)?.device;
            Some((symbol(d.tv, d.ipad), d.name.clone()))
        };
        if let Some((id, step, transfer)) = &self.progress {
            let (glyph, name) = named(id)?;
            let view = match transfer {
                Some(t) => {
                    let mut parts = vec![format!("{:.1} MB", t.received as f64 / 1e6)];
                    if t.bytes_sec > 0. {
                        parts.push(format!("{:.1} MB/s", t.bytes_sec / 1e6));
                    }
                    let done = t.received as f32 / t.total.max(1) as f32;
                    panel::hero(glyph, name, parts, done, panel::percent(t.percent()))
                }
                None => {
                    let done = matches!(step.as_str(), "Signing" | "Installing" | "Checking");
                    let turn = spinner(26.).into_any_element();
                    panel::hero(glyph, name, vec![step.clone()], done as u8 as f32, turn)
                }
            };
            return Some((id.clone(), view));
        }
        let (id, _) = self.finished.as_ref()?;
        let (glyph, name) = named(id)?;
        let detail = if id == "mac" {
            Some("In Downloads".to_owned())
        } else {
            let row = self.rows.iter().find(|r| r.device.id() == *id)?;
            days(row).map(remaining)
        };
        let done = icon(IconName::Check, 30.).into_any_element();
        let parts = detail.into_iter().collect();
        Some((id.clone(), panel::hero(glyph, name, parts, 1., done)))
    }
    fn computer(&self, cx: &mut Context<Self>) -> Option<Div> {
        if cfg!(windows) {
            return Some(
                panel::entry(
                    panel::circle(icon(IconName::Laptop, 21.), false, 42.),
                    "Exia for Windows",
                    vec![],
                    0.72,
                )
                .child(state("Coming Soon")),
            );
        }
        self.mac(cx)
    }
    #[cfg(not(target_os = "macos"))]
    fn mac(&self, _: &mut Context<Self>) -> Option<Div> {
        None
    }
    #[cfg(target_os = "macos")]
    fn mac(&self, cx: &mut Context<Self>) -> Option<Div> {
        let line = |parts| {
            panel::entry(
                panel::circle(icon(IconName::Monitor, 21.), false, 42.),
                "Exia for Mac",
                parts,
                0.72,
            )
        };
        let Some(r) = self.releases.mac.clone() else {
            return self
                .releases
                .mac_missing
                .then(|| line(vec![]).child(state("Not Out Yet")));
        };
        let line = line(offer(&r));
        if self.waits("mac") {
            return Some(line.child(state("Next")));
        }
        Some(
            line.child(
                panel::button("mac", "Download", Paint::Glass, cx)
                    .accessibility_label("Download Exia for Mac")
                    .on_click(cx.listener(move |v, _, _, cx| v.ask("mac", Job::Mac(r.clone()), cx))),
            ),
        )
    }
    fn devices(&self, cx: &mut Context<Self>) -> Div {
        let hero = self.hero();
        let active = hero.as_ref().map(|h| h.0.clone());
        let mut lines = vec![];
        if let Some((version, url)) = self
            .releases
            .desktop
            .as_ref()
            .or(self.update_fallback.as_ref())
        {
            let url = url.clone();
            let mark = panel::circle(img(self.icon.clone()).size_full().rounded_full(), false, 42.);
            lines.push(
                panel::entry(mark, "Exia Connect", vec![version.clone()], 0.72).child(
                    panel::button("connect", "Update", Paint::Yellow, cx)
                        .accessibility_label(format!("Update Exia Connect to {version}"))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                ),
            );
        }
        for (i, item) in self.rows.iter().enumerate() {
            if active.as_deref() != Some(item.device.id()) {
                lines.push(self.device(i, item, cx));
            }
        }
        if self.untrusted {
            lines.push(
                panel::entry(
                    panel::circle(icon(IconName::Smartphone, 21.), false, 42.),
                    "New Device",
                    vec![],
                    0.72,
                )
                .child(state("Unlock and Tap Trust")),
            );
        }
        let away = self.away();
        let empty = self.rows.is_empty() && away.is_empty() && !self.untrusted && hero.is_none();
        lines.extend(away);
        let mut view = column();
        if empty {
            view = view.child(if self.looking {
                panel::link(spinner(30.).into_any_element(), "Looking for Devices")
            } else {
                panel::link(
                    icon(IconName::Smartphone, 32.).into_any_element(),
                    "Plug In Your iPhone or iPad",
                )
                .child(panel::steps().w_full())
            });
            if !self.looking {
                lines.push(
                    panel::entry(
                        panel::circle(icon(IconName::Tv, 21.), false, 42.),
                        "Apple TV",
                        vec![],
                        0.72,
                    )
                    .child(
                        panel::button("add", "Set Up", Paint::Glass, cx)
                            .accessibility_label("Set up Apple TV")
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.go(Page::Add, Page::Devices);
                                cx.notify();
                            })),
                    ),
                );
            }
        }
        if active.as_deref() != Some("mac") {
            lines.extend(self.computer(cx));
        }
        view.children(hero.map(|h| h.1))
            .child(panel::list(lines).when(active.is_some() || empty, |l| l.mt(px(4.))))
            .children(self.notes().map(|n| n.mt(px(8.))))
            .child(self.footer(cx))
    }
    fn notes(&self) -> impl Iterator<Item = Div> {
        let warnings = [&self.error, &self.warning]
            .into_iter()
            .flatten()
            .map(panel::warning);
        let news = self
            .message
            .iter()
            .map(|m| panel::note(IconName::Check, panel::MINT, m));
        warnings.chain(news)
    }
    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let version = self
            .releases
            .ios
            .as_ref()
            .or(self.releases.tv.as_ref())
            .map(|r| r.version.clone());
        let ready: Vec<&Row> = match self.teams.is_empty() {
            true => vec![],
            false => self.rows.iter().filter(|e| self.due(e)).collect(),
        };
        let idle = self.progress.is_none();
        let settled = !self.rows.is_empty()
            && !self.untrusted
            && self.rows.iter().all(|r| self.state(r) == State::Current);
        let renewing = |id: &str| {
            let row = self.rows.iter().find(|r| r.device.id() == id);
            match row.map(|r| (r.installed.is_some(), self.state(r))) {
                Some((true, State::Update)) => "Updating",
                Some((true, _)) => "Renewing",
                _ => "Installing",
            }
        };
        let (label, detail) = if let Some(ids) = &self.batch {
            let at = self
                .progress
                .as_ref()
                .and_then(|(id, _, _)| ids.iter().position(|i| i == id))
                .map_or(1, |n| n + 1);
            (format!("Updating {at} of {}", ids.len()), None)
        } else if let Some((id, _, _)) = &self.progress {
            if id == "mac" {
                ("Downloading".into(), self.releases.mac.as_ref().map(|r| r.version.clone()))
            } else {
                (renewing(id).into(), version)
            }
        } else if let Some((id, _)) = &self.finished {
            let mac = id == "mac";
            let label = if mac { "Downloaded" } else { "Installed" };
            (label.into(), version)
        } else if self.offline && !self.working {
            ("Couldn’t Check for Updates".into(), None)
        } else if self.working || !self.checked {
            ("Checking…".into(), None)
        } else if settled {
            ("Up to Date".into(), version)
        } else {
            ("Exia".into(), version)
        };
        let cloud = self.offline && idle && !self.working && self.finished.is_none();
        let lead = if ready.len() >= 2 && idle && !self.waits("all") {
            let renew = ready.iter().all(|r| self.state(r) == State::Renew);
            let detail = version_tag(self.releases.ios.as_ref().filter(|_| !renew));
            let label = if renew { "Renew All" } else { "Update All" };
            panel::wide("all", label, Paint::White, None, detail, cx)
                .accessibility_label(format!("{label}, {} devices", ready.len()))
                .on_click(cx.listener(|v, _, _, cx| v.update_all(cx)))
                .into_any_element()
        } else {
            row()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .pl(px(12.))
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(if cloud {
                    icon(IconName::CloudOff, 19.).into_any_element()
                } else {
                    img(self.logo.clone()).flex_none().w(px(30.)).h(px(13.)).into_any_element()
                })
                .child(label)
                .children(detail.map(|v| panel::mono(v, 13.)))
                .into_any_element()
        };
        let busy = self.working && (idle || self.batch.is_some() || self.progress.is_some());
        row()
            .mt(px(8.))
            .gap(px(8.))
            .child(lead)
            .child(
                panel::round("check", IconName::RefreshCw, "Check for Updates", 44., busy, cx)
                    .on_click(cx.listener(|v, _, _, cx| {
                        if !v.working {
                            v.submit(Action::Refresh, cx);
                        }
                    })),
            )
            .child(
                panel::round("settings", IconName::Settings2, "Settings", 44., false, cx).on_click(
                    cx.listener(|v, _, _, cx| {
                        v.go(Page::Settings, Page::Devices);
                        cx.notify();
                    }),
                ),
            )
    }
    fn header(&self, title: impl Into<SharedString>, cx: &mut Context<Self>) -> Div {
        panel::heading(
            title,
            panel::round("close", IconName::X, "Close", 34., false, cx)
                .on_click(cx.listener(|v, _, w, cx| v.back(w, cx))),
        )
    }
    fn chip(&self) -> Option<Div> {
        let p = self.pending.as_ref()?;
        let d = &p.device;
        Some(
            panel::tile().mb(px(8.)).child(panel::entry(
                panel::circle(icon(symbol(d.tv, d.ipad), 21.), false, 42.),
                d.name.clone(),
                offer(&p.release),
                0.72,
            )),
        )
    }
    fn code_page(&self, cx: &mut Context<Self>) -> Div {
        let mut view = column()
            .child(self.header("Enter Apple’s Code", cx))
            .children(self.chip())
            .child(panel::boxes(&self.digits))
            .children(self.error.as_ref().map(|e| panel::warning(e).mt(px(8.))));
        if let Some((p, _)) = &self.challenge {
            let mut ways = row().gap(px(8.)).mt(px(8.));
            let any = p.unknown || !p.numbers.is_empty();
            if p.unknown {
                let glyph = icon(IconName::Smartphone, 17.).into_any_element();
                ways = ways.child(
                    panel::wide("trusted", "Send to a Device", Paint::Glass, Some(glyph), None, cx)
                        .on_click(cx.listener(|v, _, _, cx| v.answer(Reply::SendToDevices, cx))),
                );
            }
            for (i, number) in p.numbers.iter().enumerate() {
                let id = number.id;
                let glyph = icon(IconName::MessageSquare, 17.).into_any_element();
                let label = format!("Text ··{}", number.last_two_digits);
                ways = ways.child(
                    panel::wide(("sms", i), label, Paint::Glass, Some(glyph), None, cx)
                        .on_click(cx.listener(move |v, _, _, cx| v.answer(Reply::SendSms(id), cx))),
                );
            }
            if any {
                view = view.child(ways);
            }
        }
        let turn = self.verifying.then(|| spinner(18.).into_any_element());
        let label = if self.verifying { "Verifying…" } else { "Verify" };
        let short = !self.verifying && self.digits.len() < 6;
        view.child(
            row().mt(px(8.)).child(
                panel::faded(panel::wide("verify", label, Paint::White, turn, None, cx), short)
                    .on_click(cx.listener(|v, _, _, cx| v.submit_code(cx))),
            ),
        )
    }
    fn account_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let fields = self.input();
        let focused = |f: &Entity<InputState>| f.read(cx).focus_handle(cx).is_focused(window);
        let field = |f: &Entity<InputState>, name: &'static str| {
            let input = Input::new(f)
                .appearance(false)
                .px_0()
                .text_size(px(15.))
                .aria_label(name);
            panel::field(input, focused(f))
        };
        let (email, password) = if self.working {
            let typed = fields.email.read(cx).value();
            (
                panel::field(div().min_w_0().truncate().child(typed), false),
                panel::field("••••••••••••", false),
            )
        } else {
            (field(&fields.email, "Email"), field(&fields.password, "Password"))
        };
        let saved = if cfg!(windows) {
            "Saved only in this PC’s Credential Manager"
        } else {
            "Saved only in this Mac’s Keychain"
        };
        let arrow = if self.details { IconName::ChevronUp } else { IconName::ChevronDown };
        let lock = row()
            .h(px(40.))
            .mt(px(6.))
            .pl(px(12.))
            .pr(px(4.))
            .gap(px(10.))
            .text_size(px(13.5))
            .child(icon(IconName::Lock, 17.))
            .child(div().flex_1().min_w_0().truncate().child(saved))
            .child(
                panel::round("details", arrow, "Details", 34., false, cx).on_click(cx.listener(
                    |v, _, _, cx| {
                        v.details = !v.details;
                        cx.notify();
                    },
                )),
            );
        let label = match self.pending.as_ref() {
            _ if self.working => "Signing In…".to_owned(),
            Some(p) => format!("Sign In and {}", p.verb),
            None => "Sign In".to_owned(),
        };
        let turn = self.working.then(|| spinner(18.).into_any_element());
        column()
            .child(self.header("Apple Account", cx))
            .children(self.chip())
            .child(email)
            .child(password.mt(px(8.)))
            .child(lock)
            .when(self.details, |v| {
                v.child(
                    panel::facts(vec![
                        (IconName::CloudOff, "Never sent to Exia".into()),
                        (IconName::LogOut, "Sign Out deletes them".into()),
                        (
                            IconName::Smartphone,
                            "Apple registers this device and Exia’s App ID".into(),
                        ),
                        (IconName::Award, "Apple may issue a development certificate".into()),
                        (IconName::RefreshCw, "Renews itself with 5 days left".into()),
                        (IconName::Globe, "Signs in through isideload and a public identity server".into()),
                    ])
                    .mt(px(8.)),
                )
            })
            .children(self.error.as_ref().map(|e| panel::warning(e).mt(px(8.))))
            .child(
                row().mt(px(8.)).child(
                    panel::wide("sign-in", label, Paint::White, turn, None, cx)
                        .on_click(cx.listener(|v, _, w, cx| v.sign_in(w, cx))),
                ),
            )
    }
    fn pair_page(&self, name: &str, cx: &mut Context<Self>) -> Div {
        let short = self.digits.len() < 4;
        column()
            .child(self.header(format!("Pair {name}"), cx))
            .child(panel::boxes(&self.digits))
            .children(self.error.as_ref().map(|e| panel::warning(e).mt(px(8.))))
            .child(
                row().mt(px(8.)).child(
                    panel::faded(panel::wide("pair", "Pair", Paint::White, None, None, cx), short)
                        .on_click(cx.listener(|v, _, _, cx| v.submit_code(cx))),
                ),
            )
    }
    fn teams_page(&self, cx: &mut Context<Self>) -> Div {
        let mut list = panel::tile();
        for (i, team) in self.teams.iter().enumerate() {
            let (name, id) = split_team(team);
            let chosen = i == self.team && self.resume.is_none();
            let glyph = if i == 0 { IconName::User } else { IconName::Users };
            list = list.child(
                panel::setting(glyph, name, Some(id), i == 0)
                    .id(("team", i))
                    .role(Role::Button)
                    .rounded(px(20.))
                    .when(!self.working, |r| {
                        r.hover(|s| s.bg(white(0.06)))
                            .on_click(cx.listener(move |v, _, _, cx| v.pick_team(i, cx)))
                    })
                    .when(chosen, |r| r.child(tick())),
            );
        }
        column()
            .child(self.header("Choose a Team", cx))
            .child(list)
            .children(self.notes().map(|n| n.mt(px(8.))))
    }
    fn pick_team(&mut self, i: usize, cx: &mut Context<Self>) {
        self.page = self.came;
        if i != self.team {
            self.submit(Action::Team(i), cx);
        }
        if let Some(p) = self.resume.take() {
            let id = p.device.id().to_owned();
            self.ask(&id, Job::Install(p.device, p.release, true), cx);
        }
        cx.notify();
    }
    fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        let auto = Switch::new("auto")
            .accessibility_label("Auto-Renew")
            .color(rgb(panel::MINT))
            .checked(self.auto)
            .on_click(cx.listener(|v, on: &bool, _, cx| {
                v.auto = *on;
                v.ask("auto", Job::Auto(*on), cx);
                cx.notify();
            }));
        let wifi = Switch::new("wifi")
            .accessibility_label("Renew over Wi-Fi")
            .color(rgb(panel::MINT))
            .checked(self.wifi)
            .on_click(cx.listener(|v, on: &bool, _, cx| {
                v.wifi = *on;
                v.ask("wifi", Job::Wireless(*on), cx);
                cx.notify();
            }));
        let login = Switch::new("login")
            .accessibility_label("Open at Login")
            .color(rgb(panel::MINT))
            .checked(self.login)
            .on_click(cx.listener(|v, on: &bool, _, cx| {
                if !crate::startup::set(*on) {
                    v.error = Some("Couldn’t change Open at Login. Try again.".into());
                }
                v.login = crate::startup::on();
                cx.notify();
            }));
        let blocked = self.notify && notice::permission() == notice::Permission::Blocked;
        let notify = if blocked {
            let out = icon(IconName::ArrowUpRight, 15.);
            panel::button("allow", "Allow", Paint::Glass, cx)
                .child(out)
                .on_click(|_, _, cx| cx.open_url(notice::settings_url()))
                .into_any_element()
        } else {
            Switch::new("notify")
                .accessibility_label("Notifications")
                .color(rgb(panel::MINT))
                .checked(self.notify)
                .on_click(cx.listener(|v, on: &bool, _, cx| v.set_notify(*on, cx)))
                .into_any_element()
        };
        let toggles = panel::tile()
            .child(
                panel::setting(
                    IconName::RefreshCw,
                    "Auto-Renew",
                    Some("With 5 days left".into()),
                    true,
                )
                .child(auto),
            )
            .child(panel::setting(IconName::Wifi, "Renew over Wi-Fi", None, false).child(wifi))
            .child(panel::setting(IconName::Power, "Open at Login", None, false).child(login))
            .child(panel::setting(IconName::Bell, "Notifications", None, false).child(notify));
        let mut account = panel::tile().mt(px(8.));
        if self.teams.is_empty() {
            account = account.child(
                panel::setting(IconName::User, "Apple Account", None, true).child(
                    panel::faded(
                        panel::button("sign-in", "Sign In", Paint::White, cx),
                        self.restoring,
                    )
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.pending = None;
                        v.open_account(cx);
                    })),
                ),
            );
        } else {
            let email = self.input().email.read(cx).value().trim().to_owned();
            let email = if email.is_empty() { "Apple Account".into() } else { email };
            let several = self.teams.len() > 1;
            let (team, _) = split_team(&self.teams[self.team.min(self.teams.len() - 1)]);
            let detail = (!several).then(|| team.clone());
            account = account.child(
                panel::setting(IconName::User, email, detail, true).child(
                    panel::faded(
                        panel::button("sign-out", "Sign Out", Paint::Glass, cx),
                        self.working,
                    )
                    .on_click(cx.listener(|v, _, _, cx| v.submit(Action::SignOut, cx))),
                ),
            );
            if several {
                account = account.child(
                    panel::setting(IconName::Users, "Team", Some(team), false)
                        .id("team")
                        .role(Role::Button)
                        .rounded(px(20.))
                        .hover(|s| s.bg(white(0.06)))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.go(Page::Teams, Page::Settings);
                            cx.notify();
                        }))
                        .child(icon(IconName::ChevronRight, 18.)),
                );
            }
        }
        let add = panel::tile().mt(px(8.)).child(
            panel::setting(IconName::Plus, "Add a Device", None, true)
                .id("add")
                .role(Role::Button)
                .rounded(px(20.))
                .hover(|s| s.bg(white(0.06)))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.go(Page::Add, Page::Settings);
                    cx.notify();
                }))
                .child(icon(IconName::ChevronRight, 18.)),
        );
        let quit =
            panel::faded(panel::power(cx), self.progress.is_some()).on_click(|_, _, cx| cx.quit());
        column()
            .child(self.header("Settings", cx))
            .child(toggles)
            .child(account)
            .child(add)
            .children(self.notes().map(|n| n.mt(px(8.))))
            .child(
                row()
                    .mt(px(8.))
                    .justify_between()
                    .child(quit)
                    .child(panel::mono(env!("CARGO_PKG_VERSION"), 13.).pr(px(12.))),
            )
    }
    fn add_page(&self, cx: &mut Context<Self>) -> Div {
        let mut phone = vec![];
        if cfg!(windows) {
            phone.push((IconName::Laptop, "Open Apple Devices".into()));
        }
        phone.push((IconName::Settings2, "Turn on Developer Mode".into()));
        phone.push((IconName::ShieldCheck, "Trust your Apple Account".into()));
        let tv = if cfg!(windows) {
            vec![
                (IconName::Settings2, "Settings › Remotes and Devices".into()),
                (IconName::Tv, "Remote App and Devices".into()),
                (IconName::Check, "Pair in Exia Connect".into()),
            ]
        } else {
            vec![
                (IconName::Wifi, "Same network as this Mac".into()),
                (IconName::CodeXml, "Pair it in Xcode".into()),
            ]
        };
        column()
            .child(self.header("Add a Device", cx))
            .child(panel::section(IconName::Smartphone, "iPhone or iPad").pt(px(4.)))
            .child(panel::steps())
            .child(panel::facts(phone).mt(px(8.)))
            .child(panel::section(IconName::Tv, "Apple TV"))
            .child(panel::facts(tv))
    }
}

fn days(entry: &Row) -> Option<u64> {
    entry.expires.map(|t| {
        t.duration_since(SystemTime::now())
            .unwrap_or_default()
            .as_secs()
            .div_ceil(86400)
    })
}
fn remaining(days: u64) -> String {
    match days {
        0 => "Expired".into(),
        1 => "1 day left".into(),
        _ => format!("{days} days left"),
    }
}
fn offer(r: &Release) -> Vec<String> {
    vec![r.version.clone(), format!("{:.0} MB", r.size as f64 / 1e6)]
}
fn system(d: &Device) -> &'static str {
    if d.tv {
        "tvOS"
    } else if d.ipad {
        "iPadOS"
    } else {
        "iOS"
    }
}
fn symbol(tv: bool, ipad: bool) -> IconName {
    if tv {
        IconName::Tv
    } else if ipad {
        IconName::Tablet
    } else {
        IconName::Smartphone
    }
}
fn split_team(team: &str) -> (String, String) {
    match team.rsplit_once(" · ") {
        Some((name, id)) => (name.to_owned(), id.to_owned()),
        None => (team.to_owned(), String::new()),
    }
}
fn version_tag(release: Option<&Release>) -> Option<AnyElement> {
    release.map(|r| {
        panel::mono(r.version.clone(), 13.)
            .text_color(rgb(0x050505))
            .opacity(0.6)
            .into_any_element()
    })
}

impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(target) = self.focus.take() {
            let panel = self.panel.clone();
            let (email, password) = (self.input().email.clone(), self.input().password.clone());
            window.defer(cx, move |w, cx| match target {
                Focus::Email => email.update(cx, |s, cx| s.focus(w, cx)),
                Focus::Password => password.update(cx, |s, cx| s.focus(w, cx)),
                Focus::Panel => panel.focus(w, cx),
            });
        }
        let page = if let Some((name, _)) = &self.pair {
            self.pair_page(name, cx)
        } else if self.account && (self.challenge.is_some() || self.verifying) {
            self.code_page(cx)
        } else if self.account {
            self.account_page(window, cx)
        } else {
            match self.page {
                Page::Devices => self.devices(cx),
                Page::Settings => self.settings_page(cx),
                Page::Add => self.add_page(cx),
                Page::Teams => self.teams_page(cx),
            }
        };
        let last = self.height.clone();
        div()
            .on_children_prepainted(move |children, window, cx| {
                let Some(body) = children.first() else { return };
                let height = f32::from(body.size.height).ceil();
                if (height - last.get()).abs() < 1. {
                    return;
                }
                let first = last.get() == 0.;
                last.set(height);
                window.defer(cx, move |window, _| {
                    crate::tray::place(window, panel::WIDTH, height, first);
                });
            })
            .id("panel")
            .track_focus(&self.panel)
            .on_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| v.key(e, w, cx)))
            .size_full()
            .bg(panel::shade())
            .overflow_y_scroll()
            .font_family("Geist")
            .font_weight(FontWeight::MEDIUM)
            .text_color(white(1.))
            .child(page.w_full().flex_none().p(px(10.)))
    }
}

pub fn launch(hidden: bool, cx: &mut App) {
    let requests = crate::tray::start();
    let tray = requests.is_some();
    let view = cx.new(|cx| View::new(tray, cx));
    cx.set_global(Shell {
        view,
        window: None,
        closed: None,
    });
    if let Some(requests) = requests {
        cx.on_app_quit(|_| {
            crate::tray::stop();
            async {}
        })
        .detach();
        cx.spawn(async move |cx| {
            while let Ok(request) = requests.recv().await {
                let _ = cx.update(|cx| match request {
                    crate::tray::Request::Open => show(cx),
                    crate::tray::Request::Toggle => toggle(cx),
                    crate::tray::Request::UpdateAll => {
                        let view = cx.global::<Shell>().view.clone();
                        view.update(cx, |v, cx| v.update_all(cx));
                    }
                    crate::tray::Request::Quit => {
                        // A sign-in or a check can wait for minutes. Only an install holds Quit back.
                        let shell = cx.global::<Shell>();
                        if shell.view.read(cx).progress.is_none() {
                            cx.quit();
                        }
                    }
                });
            }
        })
        .detach();
    }
    if !hidden || !tray {
        show(cx);
    } else {
        settle_later(cx, 20);
    }
}

fn toggle(cx: &mut App) {
    let shell = cx.global::<Shell>();
    if let Some(handle) = shell.window {
        let _ = handle.update(cx, |_, window, cx| retire(window, cx));
    } else if shell
        .closed
        .is_none_or(|t| t.elapsed() > Duration::from_millis(400))
    {
        show(cx);
    }
}

pub fn show(cx: &mut App) {
    let Some((view, window)) = cx
        .try_global::<Shell>()
        .map(|s| (s.view.clone(), s.window))
    else {
        return;
    };
    if let Some(handle) = window
        && handle
            .update(cx, |_, window, _| crate::tray::front(window))
            .is_ok()
    {
        return;
    }
    // Windows keeps the GPU released while Connect sits in the tray.
    #[cfg(windows)]
    if cx.graphical_environment().is_none() {
        cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect()))
            .detach();
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(panel::WIDTH), px(320.)),
            cx,
        ))),
        app_id: Some("com.projectexia.connect".into()),
        titlebar: None,
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        crate::tray::glass(window, true);
        view.update(cx, |v, cx| v.attach(window, cx));
        view.clone()
    }) {
        Ok((handle, _)) => {
            cx.global_mut::<Shell>().window = Some(handle);
            service::open(true);
        }
        Err(e) => {
            eprintln!("Unable to open Exia Connect. {e}");
            if !cx.global::<Shell>().view.read(cx).tray {
                cx.quit();
            }
        }
    }
}

fn retire(window: &mut Window, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    if shell.window.take().is_none() {
        return;
    }
    shell.closed = Some(Instant::now());
    service::open(false);
    let view = shell.view.clone();
    view.update(cx, |v, _| {
        if !v.stays() {
            v.page = Page::Devices;
            v.error = None;
            v.message = None;
        }
    });
    crate::tray::closed();
    window.remove_window();
    settle_later(cx, 2);
}

fn settle_later(cx: &mut App, seconds: u64) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_secs(seconds))
            .await;
        let _ = cx.update(|cx| {
            if cx.try_global::<Shell>().is_none_or(|s| s.window.is_some()) {
                return;
            }
            #[cfg(windows)]
            if cx.graphical_environment().is_some() {
                cx.request_windowing(WindowingRequest::Headless).detach();
            }
            crate::tray::release_memory();
        });
    })
    .detach();
}

fn window_visible(cx: &mut App) -> bool {
    cx.try_global::<Shell>()
        .and_then(|shell| shell.window)
        .and_then(|handle| handle.update(cx, |_, window, _| crate::tray::visible(window)).ok())
        .unwrap_or(false)
}
