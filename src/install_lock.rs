use anyhow::{Context, Result, bail};
use std::fs::{File, TryLockError};
use std::path::Path;

pub fn acquire(path: &Path, busy: &'static str) -> Result<File> {
    let file = File::options()
        .read(true)
        .append(true)
        .create(true)
        .open(path)
        .context("Couldn’t open the installation lock.")?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => bail!(busy),
        Err(TryLockError::Error(err)) => Err(err).context("Couldn’t lock the installation file."),
    }
}
