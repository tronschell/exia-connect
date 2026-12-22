use isideload::{
    anisette::{
        AnisetteClientInfo,
        remote_v3::{DEFAULT_ANISETTE_V3_URL, RemoteV3AnisetteProvider},
    },
    util::storage::SideloadingStorage,
};
use serde::Deserialize;
use std::time::Duration;

const SETTINGS: &str = "https://projectexia.com/connect/sign-in.json";

// What Apple changes most often, read from Exia's site so a fix doesn't need a new Connect.
// Without an answer, or with one that makes no sense, Connect uses the values below.
#[derive(Deserialize)]
#[serde(default)]
pub struct Settings {
    pub servers: Vec<String>,
    pub mac: Option<AnisetteClientInfo>,
    pub refused: Vec<i64>,
    pub tries: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            servers: [
                DEFAULT_ANISETTE_V3_URL,
                "https://exia-identity.fly.dev",
                "https://ani.sidestore.io",
                "https://mac-ani.jkcoxson.com",
            ]
            .map(Into::into)
            .into(),
            mac: None,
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
    pub fn provider(
        &self,
        server: usize,
        storage: Box<dyn SideloadingStorage>,
    ) -> Result<RemoteV3AnisetteProvider, rootcause::Report> {
        let provider =
            RemoteV3AnisetteProvider::new(&self.servers[server], storage, "0".to_owned())?;
        Ok(match &self.mac {
            Some(mac) => provider.set_client_info_override(Some(mac.clone())),
            None => provider,
        })
    }
}
