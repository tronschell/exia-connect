use crate::account::STORE;
use isideload::{
    anisette::{
        AnisetteClientInfo,
        remote_v3::{ANISETTE_STATE_KEY, DEFAULT_ANISETTE_V3_URL, RemoteV3AnisetteProvider},
    },
    util::{keyring_storage::KeyringStorage, storage::SideloadingStorage},
};
use serde::Deserialize;
use std::time::Duration;

const SHARED: [&str; 2] = [DEFAULT_ANISETTE_V3_URL, "https://ani.sidestore.io"];
const SETTINGS: &str = "https://projectexia.com/connect/sign-in.json";

// What Apple changes most often, read from Exia's site so a fix doesn't need a new Connect.
// Without an answer, or with one that makes no sense, Connect uses the values below.
#[derive(Deserialize)]
#[serde(default)]
pub struct Settings {
    pub servers: Vec<String>,
    pub mac: AnisetteClientInfo,
    pub refused: Vec<i64>,
    pub tries: u32,
}
// Apple answers "entered incorrectly" to every address when the app isn't named, and refuses every
// machine identity made without a serial number.
fn mac() -> AnisetteClientInfo {
    let map = |v: &[(&str, &str)]| {
        v.iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    };
    AnisetteClientInfo {
        client_info:
            "<MacBookPro17,1> <Mac OS X;27.2.1;26B131> <com.apple.AuthKit/1 (com.apple.akd/1.0)>"
                .into(),
        user_agent: "akd/1.0 CFNetwork/3896.200.61 Darwin/27.2.0".into(),
        headers: map(&[("X-Apple-I-SRL-NO", "EXIACONNECT1")]),
        login_headers: map(&[
            ("X-Apple-Client-App-Name", "Exia Connect"),
            ("X-Apple-I-Client-Bundle-Id", "com.projectexia.connect"),
        ]),
    }
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            servers: [SHARED[0], SHARED[1], "https://mac-ani.jkcoxson.com"]
                .map(Into::into)
                .into(),
            mac: mac(),
            refused: vec![-29004, -22410],
            tries: 10,
        }
    }
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(6))
        .build()
}

impl Settings {
    pub async fn load() -> Self {
        Self::fetch().await.unwrap_or_default()
    }
    async fn fetch() -> Option<Self> {
        let reply = client().ok()?.get(SETTINGS).send().await.ok()?;
        let mut v: Self = reply.error_for_status().ok()?.json().await.ok()?;
        v.servers
            .retain(|s| reqwest::Url::parse(s).is_ok_and(|u| u.scheme() == "https"));
        v.servers.truncate(6);
        v.tries = v.tries.clamp(1, 20);
        (!v.servers.is_empty()).then_some(v)
    }
    // The first server from `from` on that answers. When none does, the one at `from`, so the
    // sign-in itself can say what is wrong.
    pub async fn server(&self, from: usize) -> usize {
        let Ok(client) = client() else { return from };
        for (i, url) in self.servers.iter().enumerate().skip(from) {
            let reply = client.get(format!("{url}/v3/client_info")).send().await;
            if let Ok(reply) = reply.and_then(|r| r.error_for_status())
                && reply.json::<AnisetteClientInfo>().await.is_ok()
            {
                return i;
            }
        }
        from
    }
    // The first two servers read each other's identities. Every other one makes its own, kept apart
    // so that Apple still knows this computer when the first server is back.
    fn store(&self, server: usize) -> Box<KeyringStorage> {
        let url = &self.servers[server];
        Box::new(KeyringStorage::new(if SHARED.contains(&url.as_str()) {
            STORE.to_owned()
        } else {
            format!("{STORE}.{}", url.trim_start_matches("https://"))
        }))
    }
    pub fn forget(&self, server: usize) -> bool {
        self.store(server).delete(ANISETTE_STATE_KEY).is_ok()
    }
    pub fn provider(&self, server: usize) -> Result<RemoteV3AnisetteProvider, rootcause::Report> {
        let provider = RemoteV3AnisetteProvider::new(
            &self.servers[server],
            self.store(server),
            "0".to_owned(),
        )?;
        Ok(provider.set_client_info_override(Some(self.mac.clone())))
    }
}
