use crate::device::Device;
use crate::release::BASE;
use anyhow::{Context, Result, ensure};
use isideload::{
    anisette::remote_v3::RemoteV3AnisetteProvider,
    auth::apple_account::{AppleAccount, TwoFactorCallbackParams, TwoFactorCallbackResponse},
    dev::developer_session::{
        AppIdsApi, DeveloperDeviceType, DeveloperSession, DeveloperTeam, DevicesApi, TeamsApi,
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
use std::{path::Path, time::SystemTime};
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
    KeyringStorage::new(SIGN_IN.into())
        .delete(SIGN_IN_KEY)
        .is_ok()
}

impl Account {
    pub async fn login(
        email: String,
        secret: Zeroizing<String>,
        request: impl Fn(TwoFactorCallbackParams, Challenge) + Send + Sync,
    ) -> Result<Self> {
        let provider = RemoteV3AnisetteProvider::default_provider()
            .map_err(|_| anyhow::anyhow!("Signing service unavailable."))?
            .set_storage(keyring());
        let mut account = AppleAccount::builder(&email)
            .anisette_provider(provider)
            .err_429_retries(None)
            .login(&secret, move |options: TwoFactorCallbackParams| {
                let (tx, rx) = tokio::sync::oneshot::channel();
                request(options, tx);
                async move { Ok(rx.await.unwrap_or(TwoFactorCallbackResponse::Abort)) }
            })
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "Couldn’t sign in. Check your account, verification code and network."
                )
            })?;
        drop(secret);
        let mut session = DeveloperSession::from_account(&mut account)
            .await
            .map_err(|_| anyhow::anyhow!("Couldn’t open an Apple developer session."))?;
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
        let known = self
            .session
            .list_app_ids(team, DeveloperDeviceType::Tvos)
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
                self.session
                    .add_app_id(
                        team,
                        if key == id { "ExiaTV" } else { "ExiaTopShelf" },
                        key,
                        DeveloperDeviceType::Tvos,
                    )
                    .await
                    .map_err(|_| anyhow::anyhow!("Apple couldn’t register the TV app."))?
            };
            let p = self
                .session
                .download_team_provisioning_profile(team, &identifier, DeveloperDeviceType::Tvos)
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
        self.session
            .ensure_device_registered(
                &team,
                &device.name,
                device.id(),
                device.tv.then_some(DeveloperDeviceType::Tvos),
            )
            .await
            .map_err(|e| {
                crate::tv::log(&format!(
                    "register: tv={} id={}.. len={} {e:?}",
                    device.tv,
                    device.id().get(..8).unwrap_or_default(),
                    device.id().len()
                ));
                anyhow::anyhow!(
                    "Apple couldn’t register this device. Check your account and device limit."
                )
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
