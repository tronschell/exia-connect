use crate::{
    account::Challenge,
    device::Device,
    release::{Release, Transfer},
    service::{self, Action, Config, Event, PairReply, Pending, Row},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable, Icon, Sizable,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
        switch::Switch,
    },
    prelude::*,
    *,
};
use isideload::auth::apple_account::{TwoFactorCallbackParams, TwoFactorCallbackResponse as Reply};
use std::{
    cmp::Ordering,
    collections::HashSet,
    sync::Arc,
    time::{Duration, SystemTime},
};
use zeroize::Zeroizing;

const MINT: u32 = 0x1fd1a5;
const MUTED: u32 = 0xa5a5a5;
const LINE: u32 = 0x292929;
const PANEL: u32 = 0x0e0e0e;

pub struct View {
    send: async_channel::Sender<Action>,
    _listener: Task<()>,
    icon: Arc<Image>,
    rows: Vec<Row>,
    scanned: bool,
    looking: bool,
    fitted_height: std::rc::Rc<std::cell::Cell<Option<Pixels>>>,
    // Only keep disconnected devices in memory for the current session.
    disconnected: Vec<Row>,
    needs_attention: HashSet<String>,
    pending: Option<Pending>,
    options: bool,
    details: bool,
    releases: Config,
    checked: bool,
    last_check: Option<SystemTime>,
    auto_check: Option<SystemTime>,
    offline: bool,
    account: bool,
    // Apple asked for a code on its own, during a renewal or a saved sign-in.
    prompted: bool,
    // Put the cursor in the code field the next time the window draws.
    focus_code: bool,
    teams: Vec<String>,
    team: usize,
    fields: Option<Fields>,
    challenge: Option<(TwoFactorCallbackParams, Challenge)>,
    pair: Option<(String, PairReply)>,
    working: bool,
    progress: Option<(String, String, Option<Transfer>)>,
    error: Option<String>,
    warning: Option<String>,
    message: Option<String>,
    auto: bool,
    notify: bool,
    batch: Option<Vec<String>>,
    ready: Option<crate::update::Staged>,
    update_fallback: Option<(String, String)>,
    tray: bool,
}

// Text fields belong to a window. They're rebuilt with their text whenever the window reopens.
struct Fields {
    email: Entity<InputState>,
    password: Entity<InputState>,
    code: Entity<InputState>,
    pin: Entity<InputState>,
    _pin: Subscription,
    _subscriptions: Vec<Subscription>,
}

// The view and the service outlive the window: closing to the tray drops the
// window with its GPU surfaces and caches, and Open builds a new one.
struct Shell {
    view: Entity<View>,
    window: Option<AnyWindowHandle>,
    bounds: Option<WindowBounds>,
}
impl Global for Shell {}

fn column() -> Div {
    div().flex().flex_col()
}
fn row() -> Div {
    div().flex().items_center()
}
fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn mono(text: impl Into<SharedString>) -> Div {
    div()
        .font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(text.into())
}
fn title(text: &'static str) -> impl IntoElement {
    div()
        .id(text)
        .role(Role::Heading)
        .text_size(px(28.))
        .line_height(px(40.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}
fn primary(id: &'static str, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .label(label)
        .primary()
        .rounded(px(25.))
        .large()
        .w_full()
        .h(px(48.))
        .tab_stop(true)
}
fn secondary(id: &'static str, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .label(label)
        .ghost()
        .rounded(px(18.))
        .tab_stop(true)
}
fn field(
    window: &mut Window,
    cx: &mut Context<View>,
    hint: &'static str,
    secure: bool,
    text: &str,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(hint)
            .masked(secure)
            .default_value(text.to_owned())
    })
}

// The Apple TV code. Enter presses Pair.
fn pin_field(
    window: &mut Window,
    cx: &mut Context<View>,
    text: &str,
) -> (Entity<InputState>, Subscription) {
    let pin = field(window, cx, "Code", false, text);
    let enter = cx.subscribe_in(&pin, window, |v, _, e: &InputEvent, w, cx| {
        if matches!(e, InputEvent::PressEnter { .. }) {
            v.submit_pin(w, cx);
        }
    });
    (pin, enter)
}

const STALE: Duration = Duration::from_secs(15 * 60);

impl View {
    fn new(tray: bool, cx: &mut Context<Self>) -> Self {
        let auto = service::auto_preference();
        let notify = crate::notice::preference();
        if notify {
            crate::notice::setup(true);
        }
        let remembered = crate::account::saved_sign_in().is_some();
        let (send, events) = service::start(auto);
        let listener = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let done = matches!(event, Event::Done);
                if this
                    .update(cx, |v, cx| {
                        v.receive(event);
                        v.apply_update(cx);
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
            rows: vec![],
            scanned: false,
            looking: true,
            fitted_height: Default::default(),
            disconnected: vec![],
            needs_attention: HashSet::new(),
            pending: None,
            options: false,
            details: false,
            releases: Config::default(),
            checked: false,
            last_check: None,
            auto_check: Some(SystemTime::now()),
            offline: false,
            account: false,
            prompted: false,
            focus_code: false,
            teams: vec![],
            team: 0,
            fields: None,
            challenge: None,
            pair: None,
            working: false,
            progress: None,
            error: None,
            warning: None,
            message: None,
            auto,
            notify,
            batch: None,
            ready: None,
            update_fallback: None,
            tray,
        };
        if remembered {
            view.working = view.send.try_send(Action::Restore).is_ok();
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
        let code = old.as_ref().map(|f| text(&f.code, cx)).unwrap_or_default();
        let pin = old.as_ref().map(|f| text(&f.pin, cx)).unwrap_or_default();
        drop(old);
        let email = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Apple Account email")
                .default_value(email)
        });
        let password = field(window, cx, "Password", true, password.as_str());
        let code = field(window, cx, "Verification code", true, &code);
        let (pin, enter) = pin_field(window, cx, &pin);
        let subscriptions = vec![
            // Notification permission can change in System Settings while Connect is away.
            cx.observe_window_activation(window, |v, w, cx| {
                if w.is_window_active() {
                    v.check_if_stale();
                }
                cx.notify();
            }),
            cx.subscribe_in(&email, window, |v, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    if v.input().password.read(cx).value().is_empty() {
                        v.input().password.update(cx, |s, cx| s.focus(w, cx));
                    } else {
                        v.sign_in(w, cx);
                    }
                }
            }),
            cx.subscribe_in(&password, window, |v, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    v.sign_in(w, cx);
                }
            }),
            cx.subscribe_in(&code, window, |v, _, e: &InputEvent, w, cx| {
                if matches!(e, InputEvent::PressEnter { .. }) {
                    v.sign_in(w, cx);
                }
            }),
        ];
        self.fields = Some(Fields {
            email,
            password,
            code,
            pin,
            _pin: enter,
            _subscriptions: subscriptions,
        });
        self.focus_code = self.challenge.is_some();
        let tray = self.tray;
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if tray {
                retire(window, cx);
                return true;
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
    fn receive(&mut self, event: Event) {
        match event {
            Event::Devices(rows, warning) => {
                self.warning = warning;
                self.disconnected.append(&mut self.rows);
                // A TV on its pairing screen gets its real identity once it's paired.
                self.disconnected.retain(|old| {
                    !old.device.pairing()
                        && !rows.iter().any(|r| r.device.id() == old.device.id())
                });
                self.rows = rows;
                self.scanned = true;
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
                self.rows.clear();
                self.looking = true;
                self.needs_attention.clear();
                self.error = None;
                self.account = false;
                self.prompted = false;
                self.teams = teams;
                self.team = index;
                self.options = choose;
                self.pending = None;
            }
            Event::Challenge(options, reply) => {
                self.prompted |= !self.account;
                self.account = true;
                self.options = false;
                self.focus_code = true;
                self.challenge = Some((options, reply));
            }
            Event::PairCode(name, reply) => self.pair = Some((name, reply)),
            Event::Progress(id, text, n) => {
                if self.needs_attention.remove(&id) {
                    self.error = None;
                }
                self.dismiss_prompt();
                crate::tray::busy(true);
                self.working = true;
                self.progress = Some((id, text, n));
            }
            // Update All goes on with the next device. Show this one as finished right away.
            Event::Installed(id, build, expires) => {
                if let Some(row) = self.rows.iter_mut().find(|r| r.device.id() == id) {
                    row.installed = Some(build);
                    row.expires = Some(expires);
                }
            }
            Event::Attention(id) => {
                self.needs_attention.insert(id);
            }
            Event::Message(m) => self.message = Some(m),
            Event::Failed(e) => self.error = Some(e),
            Event::Done => {
                crate::tray::busy(false);
                self.working = false;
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
    // Return to the devices once a code Apple asked for on its own is answered or timed out.
    fn dismiss_prompt(&mut self) {
        if std::mem::take(&mut self.prompted) {
            self.account = false;
        }
    }
    // Replace Connect only between tasks, never during an install, a renewal or a sign-in.
    fn apply_update(&mut self, cx: &mut Context<Self>) {
        if self.working
            || self.progress.is_some()
            || self.account
            || self.pending.is_some()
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
    fn install(&mut self, d: Device, r: Release, w: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        self.error = None;
        self.message = None;
        if self.teams.is_empty() {
            let entry = self.rows.iter().find(|e| e.device.id() == d.id());
            let verb = match entry.map(|e| self.row_status(e).0) {
                Some("Update") => "update",
                Some("Renew") => "renew",
                _ => "install",
            };
            self.pending = Some(Pending {
                bundle: entry.and_then(|e| e.bundle.clone()),
                device: d,
                release: r,
                verb,
            });
            self.options = false;
            self.account = true;
            self.details = false;
            self.refresh_tray();
            self.input().email.update(cx, |s, cx| s.focus(w, cx));
            cx.notify();
        } else {
            self.submit(Action::Install(d, r), cx);
        }
    }
    // Connected devices that already run Exia and need an Update or a Renew.
    fn batch(&self) -> Vec<(Device, Release)> {
        if self.teams.is_empty() {
            return vec![];
        }
        self.rows
            .iter()
            .filter(|e| e.installed.is_some() && !e.device.pairing())
            .filter_map(|e| {
                let (label, blocked, _, _, days) = self.row_status(e);
                let r = self.releases.for_device(&e.device)?;
                // With Auto-renew off, Renew is offered every day. Only count it when it's due.
                let due = label == "Update" || (label == "Renew" && days.is_none_or(|n| n <= 3));
                (!blocked && due).then(|| (e.device.clone(), r.clone()))
            })
            .collect()
    }
    fn update_all(&mut self, cx: &mut Context<Self>) {
        let batch = self.batch();
        if batch.len() < 2 || self.working {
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
        if !crate::notice::set_preference(on) {
            self.error = Some("Notifications changed for this session only.".into());
        }
        if on {
            crate::notice::setup(true);
        }
        cx.notify();
    }
    fn send_code(&mut self, code: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(code) = &code
            && (code.len() < 4 || !code.bytes().all(|v| v.is_ascii_digit()))
        {
            self.error = Some("Enter the code shown on your Apple TV.".into());
            cx.notify();
            return;
        }
        if let Some((_, reply)) = self.pair.take() {
            let _ = reply.send(code);
        }
        let (pin, enter) = pin_field(window, cx, "");
        if let Some(f) = self.fields.as_mut() {
            f.pin = pin;
            f._pin = enter;
        }
        self.error = None;
        cx.notify();
    }
    fn submit_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pair.is_some() {
            let code = self.input().pin.read(cx).value().trim().to_owned();
            self.send_code(Some(code), window, cx);
        }
    }
    fn pair_panel(&self, cx: &mut Context<Self>) -> Div {
        let name = self.pair.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
        column()
            .gap_4()
            .child(title("Pair Apple TV"))
            .child(caption(format!("Enter the code shown on {name}.")))
            .child(Input::new(&self.input().pin).large().aria_label("Code"))
            .child(
                primary("pair-code", "Pair")
                    .on_click(cx.listener(|v, _, w, cx| v.submit_pin(w, cx))),
            )
            .child(
                secondary("pair-cancel", "Cancel")
                    .on_click(cx.listener(|v, _, w, cx| v.send_code(None, w, cx))),
            )
    }
    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.challenge.is_some() {
            let code = self.input().code.read(cx).value().trim().to_owned();
            if code.len() != 6 || !code.bytes().all(|v| v.is_ascii_digit()) {
                self.error = Some("Enter the six digits Apple sent you.".into());
                cx.notify();
                return;
            }
            self.input().code.update(cx, |s, cx| s.set_value("", window, cx));
            self.answer(Reply::SubmitCode(code), cx);
        } else {
            let email = self.input().email.read(cx).value().trim().to_owned();
            let password = Zeroizing::new(self.input().password.read(cx).value().to_string());
            if email.is_empty() || password.is_empty() {
                self.error = Some("Enter your email and password.".into());
                cx.notify();
                return;
            }
            if self.working {
                return;
            }
            self.input().password.update(cx, |s, cx| s.set_value("", window, cx));
            self.submit(Action::Login(email, password, self.pending.clone()), cx);
        }
    }
    fn answer(&mut self, reply: Reply, cx: &mut Context<Self>) {
        if let Some((_, tx)) = self.challenge.take() {
            let _ = tx.send(reply);
        }
        self.error = None;
        cx.notify();
    }
    fn account_panel(&self, cx: &mut Context<Self>) -> Div {
        let verifying = self.challenge.is_some();
        let mut view = column().gap_4().child(title(if verifying {
            "Verify your account"
        } else {
            "Apple Account"
        }));
        if let Some((p, _)) = &self.challenge {
            view = view
                .when(p.last_error.is_some(), |s| {
                    s.child(caption("Incorrect code. Try again."))
                })
                .child(
                    Input::new(&self.input().code)
                        .large()
                        .aria_label("Verification code"),
                );
            if p.unknown {
                view = view.child(
                    secondary("trusted", "Send to a trusted device")
                        .on_click(cx.listener(|v, _, _, cx| v.answer(Reply::SendToDevices, cx))),
                );
            }
            for (i, number) in p.numbers.iter().enumerate() {
                let id = number.id;
                view = view.child(
                    Button::new(("sms", i))
                        .ghost()
                        .label(format!(
                            "Text my number ending in {}",
                            number.last_two_digits
                        ))
                        .on_click(cx.listener(move |v, _, _, cx| v.answer(Reply::SendSms(id), cx))),
                );
            }
        } else {
            view = view
                .child(
                    Input::new(&self.input().email)
                        .large()
                        .aria_label("Apple Account email")
                        .disabled(self.working),
                )
                .child(
                    Input::new(&self.input().password)
                        .large()
                        .aria_label("Password")
                        .disabled(self.working),
                )
                .child(
                    row()
                        .h(px(36.))
                        .gap(px(10.))
                        .child(Icon::new(IconName::Lock).with_size(px(17.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(if cfg!(windows) {
                                    "Saved only in this PC’s Credential Manager"
                                } else {
                                    "Saved only in this Mac’s Keychain"
                                }),
                        )
                        .child(
                            Button::new("details")
                                .child(
                                    row()
                                        .gap(px(6.))
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Details")
                                        .child(
                                            Icon::new(if self.details {
                                                IconName::ChevronUp
                                            } else {
                                                IconName::ChevronDown
                                            })
                                            .with_size(px(14.)),
                                        ),
                                )
                                .rounded(px(16.))
                                .h(px(32.))
                                .pl(px(14.))
                                .pr(px(10.))
                                .bg(rgb(0x1c1c1c))
                                .border_1()
                                .border_color(rgb(0x2a2a2a))
                                .tab_stop(true)
                                .accessibility_label("Signing details")
                                .on_click(cx.listener(|v, _, _, cx| {
                                    v.details = !v.details;
                                    cx.notify();
                                })),
                        ),
                );
            if self.details {
                view = view.child(
                    column()
                        .rounded(px(18.))
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(LINE))
                        .px_4()
                        .py_2()
                        .child(fact(IconName::CloudOff, "Never sent to Exia"))
                        .child(fact(IconName::LogOut, "Sign out deletes them"))
                        .child(rule().my(px(6.)))
                        .child(fact(
                            IconName::Smartphone,
                            "Apple registers this device and Exia’s App ID",
                        ))
                        .child(fact(
                            IconName::ShieldCheck,
                            "Apple may issue a development certificate",
                        ))
                        .child(rule().my(px(6.)))
                        .child(fact(IconName::RefreshCw, "Renews itself with 3 days left"))
                        .child(
                            fact(IconName::Globe, "Signs in through isideload and ").child(
                                div()
                                    .font_family(if cfg!(windows) { "Consolas" } else { "Menlo" })
                                    .text_size(px(13.))
                                    .child("ani.iloader.app"),
                            ),
                        ),
                );
            }
        }
        view.child(
            primary(
                "sign-in",
                if verifying {
                    "Verify"
                } else if self.working {
                    "Signing in…"
                } else if let Some(verb) = self.pending.as_ref().map(|p| p.verb) {
                    match verb {
                        "update" => "Sign in and update",
                        "renew" => "Sign in and renew",
                        _ => "Sign in and install",
                    }
                } else {
                    "Sign in"
                },
            )
            .disabled(self.working && !verifying)
            .on_click(cx.listener(|v, _, w, cx| v.sign_in(w, cx))),
        )
        .child(
            secondary("back", "Cancel")
                .disabled(self.working && !verifying)
                .on_click(cx.listener(|v, _, window, cx| {
                    v.input().password.update(cx, |s, cx| s.set_value("", window, cx));
                    v.input().code.update(cx, |s, cx| s.set_value("", window, cx));
                    v.answer(Reply::Abort, cx);
                    v.account = false;
                    v.prompted = false;
                    v.pending = None;
                    v.refresh_tray();
                    v.error = None;
                })),
        )
    }
    fn row_status(&self, entry: &Row) -> (&'static str, bool, bool, bool, Option<u64>) {
        let d = &entry.device;
        let current = entry.installed.as_ref();
        let available = self.releases.for_device(d);
        if d.pairing() {
            return ("Pair", self.working, false, false, None);
        }
        let mut blocked = self.working || available.is_none();
        let mut label = if available.is_none() {
            if !self.checked {
                "Checking…"
            } else if d.tv && self.releases.tv_missing {
                "No tvOS release"
            } else {
                "Check failed"
            }
        } else {
            "Install Exia"
        };
        let mut upgrade = false;
        let mut latest = false;
        let days = entry.expires.map(|t| {
            t.duration_since(SystemTime::now())
                .unwrap_or_default()
                .as_secs()
                .div_ceil(86400)
        });
        if let Some(release) = available {
            if entry.blocked {
                blocked = true;
                label = if d.tv { "Reconnect" } else { "Unlock device" };
            } else if !release.supports(&d.os) {
                blocked = true;
                label = "OS update required";
            } else if let Some((v, b)) = current {
                match release.compare(v, b) {
                    Ok(Ordering::Less) => {
                        label = "Newer build";
                        blocked = true;
                    }
                    Ok(Ordering::Greater) => {
                        label = "Update";
                        upgrade = true;
                    }
                    Ok(Ordering::Equal) => {
                        if days.is_none() || days.is_some_and(|n| n <= 3) || !self.auto {
                            label = "Renew";
                            upgrade = days == Some(0);
                        } else {
                            latest = true;
                        }
                    }
                    Err(_) => {
                        blocked = true;
                        label = "Check version";
                    }
                }
            }
        }
        (label, blocked, upgrade, latest, days)
    }
    fn refresh_tray(&self) {
        crate::tray::clear();
        for entry in &self.rows {
            let d = &entry.device;
            let (label, _, upgrade, latest, days) = self.row_status(entry);
            let pending = self.pending.as_ref().filter(|p| p.device.id() == d.id());
            let mut state = if let Some(p) = pending {
                match p.verb {
                    _ if self.challenge.is_some() => "Verify account",
                    "update" => "Sign in to update",
                    "renew" => "Sign in to renew",
                    _ => "Sign in to install",
                }
            } else if self.needs_attention.contains(d.id()) {
                "Needs attention"
            } else if latest || (label == "Renew" && days.is_some_and(|n| n > 3)) {
                "Up to date"
            } else if label == "Install Exia" {
                "Ready to install"
            } else if label == "Update" {
                "Update available"
            } else if label == "Renew" && days.is_none() {
                "Renew to verify expiry"
            } else if label == "Renew" {
                "Renewal due"
            } else {
                label
            }
            .to_string();
            if let Some((_, text, transfer)) =
                self.progress.as_ref().filter(|(id, _, _)| id == d.id())
            {
                state = if let Some(t) = transfer {
                    format!("{text} · {}%", t.percent())
                } else {
                    text.clone()
                };
            } else if let Some(n) = days {
                state += &format!(" · {}", remaining(n));
            }
            crate::tray::device(d, &state, upgrade);
        }
        for entry in &self.disconnected {
            let state = match self.row_status(entry).4 {
                Some(n) => format!("Disconnected · {}", remaining(n)),
                None => "Disconnected".to_owned(),
            };
            crate::tray::device(&entry.device, &state, false);
        }
        crate::tray::update_all(!self.working && self.batch().len() >= 2);
    }
    fn device_row(&self, i: usize, entry: &Row, cx: &mut Context<Self>) -> Div {
        let (label, blocked, upgrade, latest, days) = self.row_status(entry);
        let d = &entry.device;
        let current = entry.installed.as_ref();
        let available = self.releases.for_device(d);
        let mut metadata = current.map(|(v, _)| v.to_owned());
        if let Some(n) = days
            && let Some(m) = metadata.as_mut()
        {
            m.push_str(" · ");
            m.push_str(&remaining(n));
        }
        let active = self.progress.as_ref().filter(|(id, _, _)| id == d.id());
        if let Some((_, text, _)) = active {
            metadata = Some(text.clone());
        }
        let symbol = if d.tv {
            IconName::Tv
        } else if d.ipad {
            IconName::Tablet
        } else {
            IconName::Smartphone
        };
        let mut line = base_row(symbol, d.name.clone(), metadata);
        if let Some((_, _, t)) = active {
            if let Some(t) = t {
                line = line.child(mono(format!("{}%", t.percent())).text_color(rgb(0xffffff)));
            }
        } else if latest {
            line = line
                .child(
                    Icon::new(IconName::Check)
                        .with_size(px(17.))
                        .text_color(rgb(MINT)),
                )
                .child(div().text_size(px(14.)).child("Up to date"));
        } else {
            let mut button = Button::new(("install", i))
                .label(label)
                .rounded(px(20.))
                .small()
                .px_4()
                .h(px(36.))
                .tab_stop(true)
                .accessibility_label(format!("{label} on {}", d.name))
                .disabled(blocked);
            if upgrade {
                button = button.warning();
            } else {
                button = button.primary()
            }
            if d.pairing() {
                let dest = d.clone();
                button = button.on_click(cx.listener(move |v, _, w, cx| {
                        v.submit(Action::Pair(dest.clone()), cx);
                        v.input().pin.update(cx, |s, cx| s.focus(w, cx));
                    }));
            } else if let Some(release) = available {
                let dest = d.clone();
                button = button.tooltip(format!("{label} · Exia {}", release.label()));
                let r = release.clone();
                button = button.on_click(
                    cx.listener(move |v, _, w, cx| v.install(dest.clone(), r.clone(), w, cx)),
                );
            }
            let offered = available.filter(|_| matches!(label, "Install Exia" | "Update"));
            let offered = offered.filter(|_| !d.pairing());
            if let Some(r) = offered {
                button =
                    button.accessibility_label(format!("{label} on {} · {}", d.name, r.label()));
            }
            line = line.child(release_action(button, offered));
        }
        let mut group = column().child(line);
        if let Some((_, _, Some(t))) = active {
            group = group.child(meter(*t));
        }
        group
    }
    fn device_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut group = column()
            .rounded(px(23.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .px_5()
            .py_1();
        if self.rows.is_empty() {
            let label = if self.looking {
                "Looking for devices…"
            } else {
                "Connect your device"
            };
            group = group.child(
                base_row(IconName::Smartphone, label.into(), None).child(
                    secondary("connect", "How to connect")
                        .small()
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.options = true;
                            cx.notify();
                        })),
                ),
            );
        }
        for (i, item) in self.rows.iter().enumerate() {
            if i > 0 {
                group = group.child(rule());
            }
            group = group.child(self.device_row(i, item, cx));
        }
        #[cfg(target_os = "macos")]
        {
            let active = self.progress.as_ref().filter(|(id, _, _)| id == "mac");
            let mut line = base_row(IconName::Monitor, "Exia for Mac".into(), None);
            if let Some((_, _, Some(t))) = active {
                line = line.child(mono(format!("{}%", t.percent())));
                group = group.child(rule()).child(line).child(meter(*t));
            } else {
                let (label, accessible) = if self.releases.mac.is_some() {
                    ("Download", "Download Exia for Mac")
                } else if self.releases.mac_missing {
                    ("No Mac release", "No Mac release")
                } else if !self.checked {
                    ("Checking…", "Checking for a Mac release")
                } else {
                    ("Check failed", "Mac release check failed")
                };
                let mut button = Button::new("mac")
                    .rounded(px(20.))
                    .small()
                    .h(px(36.))
                    .px_4()
                    .tab_stop(true)
                    .label(label)
                    .accessibility_label(accessible)
                    .disabled(self.working || self.releases.mac.is_none());
                if let Some(r) = self.releases.mac.clone() {
                    button = button.accessibility_label(format!("{accessible} · {}", r.label()));
                    button =
                        button.on_click(cx.listener(move |v, _, _, cx| {
                            v.submit(Action::DownloadMac(r.clone()), cx)
                        }));
                }
                group = group
                    .child(rule())
                    .child(line.child(release_action(button, self.releases.mac.as_ref())));
            }
        }
        #[cfg(windows)]
        {
            group = group.child(rule()).child(
                base_row(IconName::Monitor, "Exia for Windows".into(), None)
                    .child(caption("Coming soon")),
            );
        }
        let status = if self.offline {
            "Retry update check".to_owned()
        } else if self.last_check.is_none() || (self.working && self.progress.is_none()) {
            "Checking…".to_owned()
        } else {
            match self.last_check.unwrap().elapsed().unwrap_or_default().as_secs() / 60 {
                0 => "Last checked just now".to_owned(),
                n @ 1..60 => format!("Last checked {n} min ago"),
                n => format!("Last checked {} h ago", n / 60),
            }
        };
        let foot = row().px_1().child(
            secondary("check", status)
                .small()
                .icon(IconName::RefreshCw)
                .accessibility_label("Check for updates")
                .disabled(self.working)
                .on_click(cx.listener(|v, _, _, cx| v.submit(Action::Check, cx))),
        );
        let mut heading = row().justify_between().h(px(36.)).px_2().child(
            div()
                .id("devices")
                .role(Role::Heading)
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Devices"),
        );
        let ready = self.batch();
        if let Some(ids) = &self.batch {
            let at = self
                .progress
                .as_ref()
                .and_then(|(id, _, _)| ids.iter().position(|i| i == id))
                .map_or(1, |n| n + 1);
            heading = heading.child(
                Button::new("update-all")
                    .label(format!("Updating {at} of {}", ids.len()))
                    .rounded(px(20.))
                    .small()
                    .h(px(36.))
                    .px_4()
                    .disabled(true),
            );
        } else if ready.len() >= 2 {
            heading = heading.child(
                Button::new("update-all")
                    .label("Update All")
                    .primary()
                    .rounded(px(20.))
                    .small()
                    .h(px(36.))
                    .px_4()
                    .tab_stop(true)
                    .accessibility_label(format!("Update All, {} devices", ready.len()))
                    .on_click(cx.listener(|v, _, _, cx| v.update_all(cx))),
            );
        }
        let mut panel = column()
            .gap_4()
            .child(column().gap_3().child(heading).child(group))
            .child(foot);
        if let Some((version, url)) = self
            .releases
            .desktop
            .as_ref()
            .or(self.update_fallback.as_ref())
        {
            let url = url.clone();
            panel = panel.child(
                Button::new("desktop-update")
                    .label(format!("Update Connect to {version}"))
                    .warning()
                    .rounded(px(20.))
                    .disabled(self.working)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        if let Some(warning) = &self.warning {
            panel = panel.child(caption(warning.clone()));
        }
        panel
    }
    fn options(&self, cx: &mut Context<Self>) -> Div {
        use crate::notice::{Permission, permission, settings_url};
        let notifications = setting(IconName::Bell, "Notifications");
        let notifications = if self.notify && permission() == Permission::Blocked {
            notifications.child(
                pill("allow", "Allow in Settings")
                    .child(Icon::new(IconName::ArrowUpRight).with_size(px(14.)))
                    .on_click(|_, _, cx| cx.open_url(settings_url())),
            )
        } else {
            notifications.child(
                Switch::new("notify")
                    .accessibility_label("Notifications")
                    .color(rgb(MINT))
                    .checked(self.notify)
                    .on_click(cx.listener(|v, on: &bool, _, cx| v.set_notify(*on, cx))),
            )
        };
        let toggles = card()
            .child(
                setting(IconName::RefreshCw, "Auto-renew").child(
                    Switch::new("auto")
                        .accessibility_label("Auto-renew")
                        .color(rgb(MINT))
                        .checked(self.auto)
                        .disabled(self.working)
                        .on_click(cx.listener(|v, on: &bool, _, cx| {
                            v.auto = *on;
                            v.submit(Action::Auto(*on), cx);
                        })),
                ),
            )
            .child(rule())
            .child(notifications);
        let mut account = card();
        if self.teams.is_empty() {
            account = account.child(
                setting(IconName::User, "Apple Account").child(
                    Button::new("sign-in")
                        .label("Sign In")
                        .primary()
                        .rounded(px(16.))
                        .small()
                        .h(px(32.))
                        .px(px(14.))
                        .tab_stop(true)
                        .on_click(cx.listener(|v, _, w, cx| {
                            v.pending = None;
                            v.account = true;
                            v.options = false;
                            v.input().email.update(cx, |s, cx| s.focus(w, cx));
                            cx.notify();
                        })),
                ),
            );
        } else {
            let email = self.input().email.read(cx).value().trim().to_owned();
            let single = self.teams.len() == 1;
            let who = column()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if email.is_empty() { "Apple Account".to_owned() } else { email }),
                )
                .when(single, |c| c.child(mono(self.teams[0].clone()).truncate()));
            account = account.child(
                row()
                    .min_h(px(62.))
                    .gap_3()
                    .child(Icon::new(IconName::User).with_size(px(18.)).flex_none())
                    .child(who)
                    .child(
                        pill("out", "Sign Out")
                            .disabled(self.working)
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.options = false;
                                v.submit(Action::SignOut, cx);
                            })),
                    ),
            );
            if !single {
                for (i, t) in self.teams.iter().enumerate() {
                    let chosen = i == self.team;
                    account = account.child(rule()).child(
                        div()
                            .id(("team", i))
                            .role(Role::Button)
                            .cursor_pointer()
                            .on_click(cx.listener(move |v, _, _, cx| {
                                if !chosen {
                                    v.options = false;
                                    v.submit(Action::Team(i), cx);
                                }
                            }))
                            .child(setting(IconName::Users, t.clone()).when(chosen, |r| {
                                r.child(Icon::new(IconName::Check).with_size(px(17.)))
                            })),
                    );
                }
            }
        }
        let facts = card()
            .py_2()
            .child(line(
                IconName::Smartphone,
                if cfg!(windows) {
                    "iPhone or iPad: open Apple Devices, connect over USB, unlock it and tap Trust"
                } else {
                    "iPhone or iPad: connect over USB, unlock it and tap Trust"
                },
            ))
            .child(line(
                IconName::Tv,
                if cfg!(windows) {
                    "Apple TV: open Settings › Remotes and Devices › Remote App and Devices, then Pair here"
                } else {
                    "Apple TV: pair it in Xcode on the same network"
                },
            ))
            .child(line(
                IconName::ShieldCheck,
                "On the device: turn on Developer Mode and trust the signing account",
            ))
            .child(rule().my(px(6.)))
            .child(line(IconName::Clock, "Checks for new versions every hour"))
            .child(line(
                IconName::RefreshCw,
                "Renews with 3 days left while the device is connected",
            ));
        let footer = row()
            .justify_between()
            .pl_1()
            .child(
                secondary("quit", "Quit Exia Connect")
                    .small()
                    .icon(IconName::Power)
                    .disabled(self.progress.is_some())
                    .on_click(|_, _, cx| cx.quit()),
            )
            .child(
                row().gap_3().child(mono(env!("CARGO_PKG_VERSION"))).child(
                    Button::new("done")
                        .label("Done")
                        .primary()
                        .rounded(px(20.))
                        .h(px(40.))
                        .px_5()
                        .tab_stop(true)
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.options = false;
                            cx.notify();
                        })),
                ),
            );
        column()
            .gap_3()
            .child(toggles)
            .child(account)
            .child(facts)
            .child(footer)
    }
}

fn card() -> Div {
    column()
        .rounded(px(20.))
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .px_4()
}
fn setting(icon: IconName, name: impl Into<SharedString>) -> Div {
    row()
        .min_h(px(52.))
        .gap_3()
        .child(Icon::new(icon).with_size(px(18.)).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .child(name.into()),
        )
}
fn pill(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .label(label)
        .rounded(px(16.))
        .h(px(32.))
        .px(px(14.))
        .bg(rgb(0x1c1c1c))
        .border_1()
        .border_color(rgb(0x2a2a2a))
        .tab_stop(true)
}
fn line(icon: IconName, text: &'static str) -> Div {
    row()
        .items_start()
        .gap(px(12.))
        .py(px(7.))
        .text_size(px(14.))
        .line_height(px(19.))
        .font_weight(FontWeight::MEDIUM)
        .child(Icon::new(icon).with_size(px(17.)).mt(px(1.)).flex_none())
        .child(div().flex_1().min_w_0().child(text))
}

fn remaining(days: u64) -> String {
    match days {
        0 => "Expired".into(),
        1 => "1 day left".into(),
        _ => format!("{days} days left"),
    }
}
fn fact(icon: IconName, text: &'static str) -> Div {
    row()
        .min_h(px(32.))
        .text_size(px(14.))
        .line_height(px(19.))
        .font_weight(FontWeight::MEDIUM)
        .child(Icon::new(icon).with_size(px(17.)).mr(px(12.)))
        .child(text)
}
fn rule() -> Div {
    div().h(px(1.)).bg(rgb(LINE)).w_full()
}
fn release_action(button: Button, release: Option<&Release>) -> Div {
    column()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .child(button)
        .when_some(release, |stack, release| {
            stack.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(15.))
                    .text_color(rgb(MUTED))
                    .child(release.label()),
            )
        })
}
fn base_row(icon: IconName, name: String, sub: Option<String>) -> Div {
    row()
        .h(px(78.))
        .gap_3()
        .child(Icon::new(icon).with_size(px(22.)))
        .child(
            column()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .when_some(sub, |c, t| c.child(mono(t))),
        )
}
fn meter(t: Transfer) -> Div {
    let mut stats = row().justify_between().child(mono(format!(
        "{:.1} MB / {:.1} MB",
        t.received as f64 / 1e6,
        t.total as f64 / 1e6
    )));
    if t.bytes_sec > 0. {
        stats = stats.child(mono(format!("{:.1} MB/s", t.bytes_sec / 1e6)));
    }
    column()
        .gap_2()
        .pb_4()
        .child(
            div().h(px(6.)).rounded_full().bg(rgb(LINE)).child(
                div()
                    .h_full()
                    .w(relative(t.received as f32 / t.total as f32))
                    .rounded_full()
                    .bg(rgb(MINT)),
            ),
        )
        .child(stats)
}
impl Render for View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_code) {
            let code = self.input().code.clone();
            window.defer(cx, move |w, cx| code.update(cx, |s, cx| s.focus(w, cx)));
        }
        let mut header = row()
            .gap_4()
            .px_2()
            .child(
                div()
                    .size(px(62.))
                    .rounded(px(14.))
                    .border_1()
                    .border_color(rgb(LINE))
                    .overflow_hidden()
                    .child(img(self.icon.clone()).size_full()),
            )
            .child(div().flex_1().child(title("Exia Connect")));
        if !self.account && self.pair.is_none() {
            header = header.child(
                secondary("collapse", "")
                    .small()
                    .icon(IconName::ChevronDown)
                    .accessibility_label("Collapse to tray")
                    .tooltip("Collapse to tray")
                    .on_click(cx.listener(|v, _, window, cx| {
                        if v.tray {
                            retire(window, cx);
                            window.remove_window();
                            crate::tray::reveal();
                        } else {
                            window.minimize_window();
                        }
                    })),
            );
            header = header.child(
                Button::new("options")
                    .icon(IconName::Ellipsis)
                    .accessibility_label("Options")
                    .rounded(px(20.))
                    .tab_stop(true)
                    .disabled(self.working)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.options = !v.options;
                        v.message = None;
                        v.error = None;
                        cx.notify();
                    })),
            );
        }
        let mut body = column()
            .w_full()
            .max_w(px(660.))
            .p_6()
            .gap_6()
            .child(header);
        body = body.child(if self.pair.is_some() {
            self.pair_panel(cx)
        } else if self.account {
            self.account_panel(cx)
        } else if self.options {
            self.options(cx)
        } else {
            self.device_panel(cx)
        });
        if let Some(e) = &self.error {
            body = body.child(caption(e.clone()).text_color(rgb(0xffac92)));
        }
        if let Some(m) = &self.message {
            body = body.child(caption(m.clone()).text_color(rgb(MINT)));
        }
        let last_height = self.fitted_height.clone();
        let ready = self.scanned;
        div()
            .on_children_prepainted(move |children, window, cx| {
                if !ready || window.is_fullscreen() || window.is_maximized() {
                    return;
                }
                let Some(body) = children.first() else { return };
                let viewport = window.viewport_size();
                // Stop fitting after a manual resize. Allow a pixel of rounding at fractional DPI.
                if let Some(previous) = last_height.get()
                    && (f32::from(viewport.height) - f32::from(previous)).abs() > 1.
                {
                    return;
                }
                let height = px(f32::from(body.size.height).ceil().clamp(330., 640.));
                last_height.set(Some(height));
                if (f32::from(viewport.height) - f32::from(height)).abs() > 1. {
                    window.defer(cx, move |window, _| {
                        window.resize(size(viewport.width, height));
                    });
                }
            })
            .id("window")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(0x000000))
            .text_color(rgb(0xffffff))
            .text_size(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .child(body.flex_none())
    }
}

// Starts Connect: the service, the menu bar or tray icon and, unless launched hidden, the window.
pub fn launch(hidden: bool, cx: &mut App) {
    let requests = crate::tray::start();
    let tray = requests.is_some();
    let view = cx.new(|cx| View::new(tray, cx));
    cx.set_global(Shell {
        view,
        window: None,
        bounds: None,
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

// Brings the window forward, building it again if it was closed to the tray.
pub fn show(cx: &mut App) {
    let Some((view, window, bounds)) = cx
        .try_global::<Shell>()
        .map(|s| (s.view.clone(), s.window, s.bounds))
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
    let bounds = bounds.unwrap_or_else(|| {
        WindowBounds::Windowed(Bounds::centered(None, size(px(524.), px(494.)), cx))
    });
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(470.), px(330.))),
        app_id: Some("com.projectexia.connect".into()),
        titlebar: Some(TitlebarOptions {
            title: Some("Exia Connect".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        view.update(cx, |v, cx| v.attach(window, cx));
        view.clone()
    }) {
        Ok((handle, _)) => {
            cx.global_mut::<Shell>().window = Some(handle);
            let _ = handle.update(cx, |_, window, _| {
                crate::tray::lean(window);
                crate::tray::front(window);
            });
            cx.activate(true);
        }
        Err(e) => {
            eprintln!("Unable to open Exia Connect. {e}");
            if !cx.global::<Shell>().view.read(cx).tray {
                cx.quit();
            }
        }
    }
}

// The window is closing to the tray: remember where it was, then return the memory it used.
fn retire(window: &mut Window, cx: &mut App) {
    // Reopen at the same place and content size. The frame also counts the title bar.
    let viewport = window.viewport_size();
    let shell = cx.global_mut::<Shell>();
    shell.bounds = Some(match window.window_bounds() {
        WindowBounds::Windowed(frame) => WindowBounds::Windowed(Bounds::new(frame.origin, viewport)),
        other => other,
    });
    shell.window = None;
    settle_later(cx, 2);
}

// Once the window is gone and Connect waits in the tray: release the GPU on
// Windows and hand freed memory back to the system.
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
