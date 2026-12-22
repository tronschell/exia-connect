use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    Extra,
    [
        ArrowUpRight, Award, CloudOff, CodeXml, Laptop, Lock, LockOpen, LogOut, MessageSquare,
        Monitor, Plug, Power, ShieldCheck, Smartphone, Tablet, Tv, Users, Wifi, X
    ]
);

// The component icons plus the few Connect adds, instead of the whole icon catalog.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = Extra.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(Extra.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
