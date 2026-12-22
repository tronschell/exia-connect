use crate::device::Device;
use crate::identity::Settings;
use crate::release::BASE;
use anyhow::{Context, Result, ensure};
use isideload::{
    SideloadError,
    anisette::{AnisetteDataGenerator, AnisetteProvider, remote_v3::ANISETTE_STATE_KEY},
    auth::{
        apple_account::{
            AppToken, AppleAccount, TwoFactorCallbackParams, TwoFactorCallbackResponse,
        },
        grandslam::GrandSlam,
    },
    dev::developer_session::{
        DeveloperSession, DeveloperTeam, DevicesApi, TeamsApi,
    },
    sideload::{
        SideloaderBuilder,
        application::Application,
        builder::{ExtensionsBehavior, ExtensionsBehaviorSelection, MaxCertsBehavior},
        cert_identity::CertificateIdentity,
        sign,
    },
    util::{
        callbacks::{ExtensionsBehaviorCallbackBox, MaxCertsCallbackBox},
        keyring_storage::KeyringStorage,
        storage::SideloadingStorage,
    },
};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use zeroize::Zeroizing;

pub struct Account {
    session: DeveloperSession,
    email: String,
    teams: Vec<DeveloperTeam>,
    index: usize,
}
pub type Challenge = tokio::sync::oneshot::Sender<TwoFactorCallbackResponse>;
const STORE: &str = "com.projectexia.connect.signing";
fn keyring() -> Box<KeyringStorage> {
    Box::new(KeyringStorage::new(STORE.into()))
}

// Since Dec 22, 2026 Apple refuses about half of all newly made machine identities, and always
// answers the same for one identity, before it looks at the password. Another one gets through.
// Refused tries don't count toward locking the account.
fn apple_code(e: &rootcause::Report) -> Option<i64> {
    e.iter_reports()
        .find_map(|r| match r.downcast_current_context::<SideloadError>()? {
            SideloadError::AuthWithMessage(code, _) => Some(*code),
            _ => None,
        })
}

const SIGN_IN: &str = "com.projectexia.connect.account";
const SIGN_IN_KEY: &str = "apple-account";
#[derive(serde::Serialize)]
struct SignInRef<'a> {
    email: &'a str,
    password: &'a str,
    team: Option<&'a str>,
}
#[derive(serde::Deserialize)]
struct SignInData {
    email: String,
    password: String,
    team: Option<String>,
}
pub struct SavedSignIn {
    pub email: String,
    pub password: Zeroizing<String>,
    pub team: Option<String>,
}
pub fn saved_sign_in() -> Option<SavedSignIn> {
    let data = Zeroizing::new(
        KeyringStorage::new(SIGN_IN.into())
            .retrieve(SIGN_IN_KEY)
            .ok()??,
    );
    let v: SignInData = serde_json::from_str(&data).ok()?;
    Some(SavedSignIn {
        email: v.email,
        password: Zeroizing::new(v.password),
        team: v.team,
    })
}
pub fn save_sign_in(email: &str, password: &str, team: Option<&str>) -> bool {
    serde_json::to_string(&SignInRef {
        email,
        password,
        team,
    })
    .map(Zeroizing::new)
    .is_ok_and(|v| {
        KeyringStorage::new(SIGN_IN.into())
            .store(SIGN_IN_KEY, &v)
            .is_ok()
    })
}
pub fn forget_sign_in() -> bool {
    let store = KeyringStorage::new(SIGN_IN.into());
    let session = store.delete(SESSION_KEY).is_ok();
    store.delete(SIGN_IN_KEY).is_ok() && session
}

// Apple's answer to a sign-in. Kept beside the password, it saves a new sign-in at every launch.
const SESSION_KEY: &str = "apple-session";
#[derive(serde::Serialize, serde::Deserialize)]
struct Session {
    email: String,
    adsid: String,
    token: String,
}
impl Session {
    fn save(&self) {
        if let Ok(data) = serde_json::to_vec(self).map(Zeroizing::new) {
            let _ = KeyringStorage::new(SIGN_IN.into()).store_data(SESSION_KEY, &data);
        }
    }
    fn saved(email: &str) -> Option<Self> {
        let data = KeyringStorage::new(SIGN_IN.into())
            .retrieve_data(SESSION_KEY)
            .ok()?
            .map(Zeroizing::new)?;
        serde_json::from_slice::<Self>(&data)
            .ok()
            .filter(|s| s.email.eq_ignore_ascii_case(email))
    }
    fn open(self, client: Arc<GrandSlam>, identity: AnisetteDataGenerator) -> DeveloperSession {
        let token = AppToken {
            token: self.token,
            duration: 0,
            expiry: 0,
        };
        DeveloperSession::new(token, self.adsid, client, identity)
    }
}

// The person closed the verification step. Nothing went wrong, so nothing is reported.
#[derive(Debug)]
pub struct Canceled;
impl std::fmt::Display for Canceled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sign-in canceled.")
    }
}
impl std::error::Error for Canceled {}

impl Account {
    pub async fn login(
        email: String,
        secret: Zeroizing<String>,
        request: impl Fn(TwoFactorCallbackParams, Challenge) + Send + Sync,
    ) -> Result<Self> {
        let canceled = Arc::new(AtomicBool::new(false));
        let asked = AtomicBool::new(false);
        let settings = Settings::load().await;
        let mut server = settings.server(0).await;
        let mut attempt = 1;
        let mut account = loop {
            let provider = settings
                .provider(server, keyring())
                .map_err(|_| anyhow::anyhow!("Signing service unavailable."))?;
            let flag = canceled.clone();
            let refused = match AppleAccount::builder(&email)
                .anisette_provider(provider)
                .err_429_retries(None)
                .login(&secret, |options: TwoFactorCallbackParams| {
                    asked.store(true, Ordering::Relaxed);
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    request(options, tx);
                    let flag = flag.clone();
                    async move {
                        let reply = rx.await.unwrap_or(TwoFactorCallbackResponse::Abort);
                        flag.store(
                            matches!(reply, TwoFactorCallbackResponse::Abort),
                            Ordering::Relaxed,
                        );
                        Ok(reply)
                    }
                })
                .await
            {
                Ok(account) => break account,
                Err(e) => e,
            };
            if canceled.load(Ordering::Relaxed) {
                return Err(Canceled.into());
            }
            let code = apple_code(&refused);
            let again = !asked.load(Ordering::Relaxed)
                && match code {
                    Some(c) => {
                        settings.refused.contains(&c)
                            && attempt < settings.tries
                            && keyring().delete(ANISETTE_STATE_KEY).is_ok()
                    }
                    None => {
                        let next = server + 1;
                        let down = crate::friendly::server_down(&refused)
                            && next < settings.servers.len();
                        if down {
                            server = settings.server(next).await;
                        }
                        down
                    }
                };
            if !again {
                return Err(crate::friendly::sign_in(code, &refused));
            }
            attempt += 1;
        };
        drop(secret);
        let token = account
            .get_app_token("xcode.auth")
            .await
            .map_err(|e| crate::friendly::sign_in(apple_code(&e), &e))?;
        let adsid = account
            .spd
            .as_ref()
            .and_then(|d| d.get("adsid")?.as_string())
            .context("Couldn’t sign in to Apple. Try again in a few minutes.")?
            .to_owned();
        let kept = Session {
            email: email.clone(),
            adsid,
            token: token.token,
        };
        kept.save();
        let session = kept.open(account.grandslam_client, account.anisette_generator);
        Self::open(session, email).await
    }
    // Apple decides how long a session lasts, so ask Apple instead of guessing.
    pub async fn resume(email: &str) -> Option<Self> {
        let kept = Session::saved(email)?;
        let settings = Settings::load().await;
        let server = settings.server(0).await;
        let provider = settings.provider(server, keyring()).ok()?;
        let info = provider.get_client_info().await.ok()?;
        let client = Arc::new(GrandSlam::new(info, false, None).await.ok()?);
        let identity = AnisetteDataGenerator::new(Arc::new(tokio::sync::RwLock::new(provider)));
        Self::open(kept.open(client, identity), email.to_owned())
            .await
            .ok()
    }
    pub async fn alive(&mut self) -> bool {
        self.session.list_teams().await.is_ok_and(|t| !t.is_empty())
    }
    async fn open(mut session: DeveloperSession, email: String) -> Result<Self> {
        let teams = session
            .list_teams()
            .await
            .map_err(|_| anyhow::anyhow!("Couldn’t load your developer teams."))?;
        ensure!(
            !teams.is_empty(),
            "Activate your Apple developer account at developer.apple.com, then sign in again."
        );
        Ok(Self {
            session,
            email,
            teams,
            index: 0,
        })
    }
    pub fn teams(&self) -> Vec<String> {
        self.teams
            .iter()
            .map(|t| {
                format!(
                    "{} · {}",
                    t.name.as_deref().unwrap_or("Personal Team"),
                    t.team_id
                )
            })
            .collect()
    }
    pub fn email(&self) -> &str {
        &self.email
    }
    pub fn team_id(&self) -> &str {
        &self.teams[self.index].team_id
    }
    pub fn team_index(&self) -> usize {
        self.index
    }
    pub fn select_team(&mut self, id: &str) -> bool {
        match self.teams.iter().position(|t| t.team_id == id) {
            Some(i) => {
                self.index = i;
                true
            }
            None => false,
        }
    }
    pub fn select(&mut self, i: usize) -> Result<()> {
        ensure!(i < self.teams.len(), "Choose an available signing team.");
        self.index = i;
        Ok(())
    }
    pub fn bundle(&self) -> String {
        format!("{BASE}.{}", self.teams[self.index].team_id)
    }
    // The high-level signer always requests iOS profiles. tvOS has its own
    // device, App ID and provisioning endpoints (including Top Shelf).
    async fn sign_tv(&mut self, app: &Path, team: &DeveloperTeam) -> Result<()> {
        let mut bundle = Application::new(app.to_owned())
            .map_err(|_| anyhow::anyhow!("Invalid Apple TV app."))?;
        let id = self.bundle();
        bundle
            .update_bundle_id(BASE, &id)
            .map_err(|_| anyhow::anyhow!("Couldn’t identify Exia for TV."))?;
        let identity = CertificateIdentity::retrieve::<MaxCertsCallbackBox>(
            "Exia Connect",
            &self.email,
            &mut self.session,
            team,
            keyring().as_ref(),
            &MaxCertsBehavior::Error,
        )
        .await
        .map_err(|_| anyhow::anyhow!("Apple couldn’t provide a signing certificate."))?;
        let known = portal_tv::app_ids(&mut self.session, team)
            .await
            .map_err(|_| anyhow::anyhow!("Apple TV signing is unavailable for this team."))?;
        let mut profiles = Vec::new();
        let mut main = None;
        for part in std::iter::once(&bundle.bundle).chain(bundle.bundle.app_extensions().iter()) {
            let key = part
                .bundle_identifier()
                .context("Missing TV app identifier.")?;
            ensure!(
                key == id || key == format!("{id}.topshelf"),
                "Unexpected Apple TV extension."
            );
            part.write_info()
                .map_err(|_| anyhow::anyhow!("Unable to prepare Apple TV metadata."))?;
            let identifier = if let Some(found) = known.app_ids.iter().find(|v| v.identifier == key)
            {
                found.clone()
            } else {
                portal_tv::add_app_id(
                    &mut self.session,
                    team,
                    if key == id { "ExiaTV" } else { "ExiaTopShelf" },
                    key,
                )
                .await
                    .map_err(|_| anyhow::anyhow!("Apple couldn’t register the TV app."))?
            };
            let p = portal_tv::profile(&mut self.session, team, &identifier)
                .await
                .map_err(|_| anyhow::anyhow!("Apple couldn’t provision this Apple TV."))?;
            if key == id {
                main = Some(p);
            } else {
                let ent =
                    apple_codesign_quick::ProvisioningProfile::parse(p.encoded_profile.as_ref())?
                        .entitlements()
                        .clone();
                profiles.push((key.to_owned(), p, ent));
            }
        }
        sign::sign(
            &mut bundle,
            &identity,
            &main.context("Missing TV profile.")?,
            &mut profiles,
            &None,
            team,
            Some(|_| async {}),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Apple TV signing failed."))?;
        Ok(())
    }
    pub async fn sign(&mut self, device: &Device, app: &Path) -> Result<SystemTime> {
        let team = self.teams[self.index].clone();
        let registered = if device.tv {
            portal_tv::ensure_device(&mut self.session, &team, &device.name, device.id()).await
        } else {
            self.session
                .ensure_device_registered(&team, &device.name, device.id(), None)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))
        };
        registered.map_err(|_| {
            anyhow::anyhow!("Apple couldn’t register this device. Check your account and device limit.")
        })?;
        if device.tv {
            self.sign_tv(app, &team).await?;
        } else {
            let mut signer =
                SideloaderBuilder::<MaxCertsCallbackBox, ExtensionsBehaviorCallbackBox>::new(
                    self.session.clone(),
                    self.email.clone(),
                )
                .machine_name("Exia Connect".to_owned())
                .storage(keyring())
                .max_certs_behavior(MaxCertsBehavior::Error)
                .extensions_behavior(ExtensionsBehaviorSelection::Fixed(
                    ExtensionsBehavior::RegisterAll,
                ))
                .build();
            let (path, _) = signer
                .sign_app(
                    app.to_path_buf(),
                    Some(team.clone()),
                    false,
                    Some(|_| async {}),
                    None,
                    Some(device.id()),
                )
                .await
                .map_err(crate::friendly::signing)?;
            ensure!(app == path, "Unexpected signed application path.");
        }
        let mut expiry = None;
        let mut paths = vec![app.to_path_buf()];
        if app.join("PlugIns").exists() {
            for item in std::fs::read_dir(app.join("PlugIns"))? {
                let path = item?.path();
                if path.extension().is_some_and(|v| v == "appex") {
                    paths.push(path);
                }
            }
        }
        for part in paths {
            let data = std::fs::read(part.join("embedded.mobileprovision"))?;
            let profile = apple_codesign_quick::ProvisioningProfile::parse(&data)
                .context("Invalid signing profile.")?;
            ensure!(
                profile
                    .plist()
                    .get("Platform")
                    .and_then(plist::Value::as_array)
                    .is_some_and(|a| a
                        .iter()
                        .any(|n| n.as_string() == Some(if device.tv { "tvOS" } else { "iOS" })))
                    && profile.team_id() == team.team_id
                    && profile
                        .plist()
                        .get("ProvisionedDevices")
                        .and_then(plist::Value::as_array)
                        .is_some_and(|list| list
                            .iter()
                            .any(|v| v.as_string() == Some(device.id()))),
                "The profile doesn’t cover this device."
            );
            let end = profile
                .plist()
                .get("ExpirationDate")
                .and_then(plist::Value::as_date)
                .context("Missing expiration date.")?;
            let end = SystemTime::from(end);
            expiry = Some(expiry.map_or(end, |e: SystemTime| e.min(end)));
        }
        expiry.context("Missing profile expiry.")
    }
}

/// Apple's developer portal serves tvOS through its iOS routes and picks the
/// platform from two request fields. A `tvos/` route answers 404.
mod portal_tv {
    use anyhow::{Result, anyhow};
    use isideload::dev::{
        app_ids::{AppId, ListAppIdsResponse, Profile},
        developer_session::DeveloperSession,
        devices::DeveloperDevice,
        teams::DeveloperTeam,
    };
    use plist::{Dictionary, Value};

    fn url(endpoint: &str) -> String {
        format!(
            "https://developerservices2.apple.com/services/QH65B2/ios/{endpoint}.action?clientId=XABBG36SBA"
        )
    }
    fn body(team: &DeveloperTeam, extra: &[(&str, &str)]) -> Dictionary {
        let mut d = Dictionary::new();
        d.insert("teamId".into(), Value::String(team.team_id.clone()));
        for (k, v) in extra {
            d.insert((*k).into(), Value::String((*v).into()));
        }
        d.insert("DTDK_Platform".into(), Value::String("tvos".into()));
        d.insert("subPlatform".into(), Value::String("tvOS".into()));
        d
    }
    fn fail(step: &str, e: impl std::fmt::Debug) -> anyhow::Error {
        let detail = format!("{e:?}");
        crate::tv::log(&format!("portal {step}: {}", detail.lines().next().unwrap_or_default()));
        anyhow!(detail)
    }

    pub async fn ensure_device(
        s: &mut DeveloperSession,
        team: &DeveloperTeam,
        name: &str,
        udid: &str,
    ) -> Result<()> {
        let devices: Vec<DeveloperDevice> = s
            .send_dev_request(&url("listDevices"), body(team, &[]), "devices")
            .await
            .map_err(|e| fail("listDevices", e))?;
        if devices.iter().any(|d| d.device_number.eq_ignore_ascii_case(udid)) {
            return Ok(());
        }
        let name: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
            .collect();
        let name = if name.trim().is_empty() { "Apple TV".to_owned() } else { name };
        match s
            .send_dev_request::<DeveloperDevice>(
                &url("addDevice"),
                body(team, &[("name", &name), ("deviceNumber", udid)]),
                "device",
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if format!("{e:?}").to_ascii_lowercase().contains("already exists") => Ok(()),
            Err(e) => Err(fail("addDevice", e)),
        }
    }

    pub async fn app_ids(s: &mut DeveloperSession, team: &DeveloperTeam) -> Result<ListAppIdsResponse> {
        let response = s
            .send_dev_request_no_response(&url("listAppIds"), body(team, &[]))
            .await
            .map_err(|e| fail("listAppIds", e))?;
        plist::from_value(&Value::Dictionary(response)).map_err(|e| fail("listAppIds parse", e))
    }

    pub async fn add_app_id(
        s: &mut DeveloperSession,
        team: &DeveloperTeam,
        name: &str,
        identifier: &str,
    ) -> Result<AppId> {
        s.send_dev_request(
            &url("addAppId"),
            body(team, &[("identifier", identifier), ("name", name)]),
            "appId",
        )
        .await
        .map_err(|e| fail("addAppId", e))
    }

    pub async fn profile(s: &mut DeveloperSession, team: &DeveloperTeam, app: &AppId) -> Result<Profile> {
        s.send_dev_request(
            &url("downloadTeamProvisioningProfile"),
            body(team, &[("appIdId", &app.app_id_id)]),
            "provisioningProfile",
        )
        .await
        .map_err(|e| fail("downloadTeamProvisioningProfile", e))
    }
}
