//! Translate transport and OS failures at the UI boundary. Do not print requests,
//! credentials, raw installation logs, device identifiers or Apple responses.
use std::io::ErrorKind;

pub fn message(e: &anyhow::Error) -> String {
    if let Some(err) = e.downcast_ref::<reqwest::Error>() {
        return match err.status().map(|s| s.as_u16()) {
            Some(401 | 403) => "Download access denied. Check for updates before trying again.",
            Some(404 | 410) => "This release is no longer available. Check for updates.",
            Some(429) => "Too many requests. Wait a few minutes and try again.",
            Some(500..=599) => "The download service is unavailable. Try again later.",
            _ if err.is_timeout() => "Download timed out. Reconnect and try again.",
            _ if err.is_connect() => "Can’t reach the Exia download server. Check your connection.",
            _ => "Download interrupted. Try again.",
        }
        .into();
    }
    if let Some(err) = e.downcast_ref::<std::io::Error>() {
        let label = match err.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                "Not enough disk space. Free space and try again."
            }
            ErrorKind::ReadOnlyFilesystem => "The destination is read-only. Use a writable folder.",
            ErrorKind::PermissionDenied => {
                "Access denied. Check folder permissions and close any running copy."
            }
            ErrorKind::TimedOut | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe => {
                "Connection interrupted. Reconnect your device and retry."
            }
            ErrorKind::AlreadyExists => {
                "The destination already exists. Your existing copy was preserved."
            }
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof => {
                "File incomplete. Download a fresh copy."
            }
            _ => "",
        };
        if !label.is_empty() {
            return label.into();
        }
    }
    if e.is::<zip::result::ZipError>() {
        return "Damaged package. Download a fresh copy.".into();
    }
    if e.is::<plist::Error>() || e.is::<serde_json::Error>() {
        return "Invalid release data. Check for updates.".into();
    }
    let label = e.to_string();
    if label.len() > 230
        || label.contains("://")
        || label.contains("/Users/")
        || label.contains("\\Users\\")
    {
        return "Unable to finish. Reconnect, check for updates and retry.".into();
    }
    label
}

pub fn server_down(detail: impl std::fmt::Display) -> bool {
    detail.to_string().to_ascii_lowercase().contains("anisette")
}

// Apple's answer to a sign-in. An unknown answer keeps its number, so a report can be traced.
pub fn sign_in(code: Option<i64>, detail: impl std::fmt::Display) -> anyhow::Error {
    let text = detail.to_string().to_ascii_lowercase();
    let label = match code {
        Some(-20970) => {
            "Apple didn’t accept this email (error -20970). If it has no typo, try again later."
        }
        Some(-20101 | -22406) => {
            "Apple says the email or password is wrong. App-specific passwords don’t work here."
        }
        Some(-20209) => "Apple locked this account. Unlock it at iforgot.apple.com.",
        Some(-20755) => "Apple says this account isn’t active. Check it at account.apple.com.",
        Some(-29004 | -22410) => {
            "Apple refused this sign-in, not your password. Try again in a few minutes."
        }
        Some(n) => return anyhow::anyhow!("Apple refused the sign-in (error {n}). Try again later."),
        None if text.contains("additional authentication") => {
            "Apple needs one more step. Sign in at account.apple.com, then try again."
        }
        None if text.contains("gsa.apple.com")
            && ["429", "500", "502", "503", "504"]
                .iter()
                .any(|n| text.contains(&format!("({n} "))) =>
        {
            "Apple’s sign-in is busy. Try again in a few minutes."
        }
        None if server_down(&text) => {
            "The sign-in service isn’t answering. Try again in a few minutes."
        }
        None if text.contains("error sending request") => {
            "Can’t reach Apple. Check your connection."
        }
        None if text.contains("failed to verify") => {
            "Apple didn’t accept that code. Sign in again for a new one."
        }
        None if text.contains("2fa") => "Apple couldn’t send a code. Try again in a few minutes.",
        None => "Couldn’t sign in to Apple. Try again in a few minutes.",
    };
    anyhow::anyhow!(label)
}

// Classify actionable Apple failures without showing or retaining their raw details.
pub fn signing(detail: impl std::fmt::Display) -> anyhow::Error {
    let text = detail.to_string().to_ascii_lowercase();
    let label = if text.contains("certificat")
        && (text.contains("limit")
            || text.contains("maximum")
            || text.contains("maxcert")
            || text.contains("too many"))
    {
        "Apple’s certificate limit was reached. Review your developer account. No certificate was revoked."
    } else if text.contains("session") || text.contains("401") {
        "Apple session expired. Sign out and sign back in."
    } else if text.contains("keychain") || text.contains("keyring") {
        "Unlock your system credential store and try again."
    } else if text.contains("agreement") || text.contains("terms") {
        "Review the developer terms with Apple, then try again."
    } else if text.contains("app id") || text.contains("app identifier") {
        "Apple couldn’t register the App IDs. Check your team’s App ID limit."
    } else if text.contains("provision") {
        "Apple couldn’t issue a profile. Check the team and registered device."
    } else if text.contains("429") {
        "Apple has limited requests. Wait before signing again."
    } else {
        "Couldn’t sign Exia. Check the team, available App IDs and certificates."
    };
    anyhow::anyhow!(label)
}
