use std::{
    fs::File,
    io,
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;

use crate::data_file;

const DAY: u64 = 24 * 60 * 60;
pub(super) const LIFETIME: u64 = 30 * DAY;
pub(super) const GRANT_LIFETIME: u64 = 5 * 60;

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

pub(super) fn secret() -> String {
    let mut bytes = [0; 32];
    getrandom::getrandom(&mut bytes).expect("the system random source works");
    URL_SAFE_NO_PAD.encode(bytes)
}

fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct DeviceId(String);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    pub(crate) id: DeviceId,
    pub(crate) label: String,
    pub(crate) origin: String,
    digest: String,
    pub(crate) created: u64,
    pub(crate) last_used: u64,
    #[serde(skip)]
    written: u64,
}

impl Device {
    fn needs_save(&self) -> bool {
        self.last_used.saturating_sub(self.written) >= DAY
    }

    fn expired(&self, now: u64) -> bool {
        now.saturating_sub(self.last_used) > LIFETIME
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    devices: Vec<Device>,
}

struct Grant {
    digest: String,
    origin: String,
    expires: u64,
}

struct State {
    devices: Vec<Device>,
    grant: Option<Grant>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Signed {
    pub(crate) device: DeviceId,
    pub(crate) expires: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Unknown,
    Expired,
    WrongOrigin,
}

pub(crate) struct Devices {
    path: PathBuf,
    state: Mutex<State>,
    write: Mutex<()>,
    revoked: watch::Sender<u64>,
    _lock: File,
}

impl Devices {
    pub(crate) fn load(path: PathBuf, lock: File, now: u64) -> io::Result<Self> {
        let file: Saved = data_file::read_json(&path)?.unwrap_or_default();
        let mut devices = file.devices;
        devices.retain(|device| !device.expired(now));
        for device in &mut devices {
            device.written = device.last_used;
        }
        Ok(Self {
            path,
            state: Mutex::new(State {
                devices,
                grant: None,
            }),
            write: Mutex::new(()),
            revoked: watch::Sender::new(0),
            _lock: lock,
        })
    }

    pub(crate) fn list(&self, now: u64) -> Vec<Device> {
        let state = self.state.lock().unwrap();
        state
            .devices
            .iter()
            .filter(|device| !device.expired(now))
            .cloned()
            .collect()
    }

    pub(crate) fn grant(&self, origin: &str, now: u64) -> String {
        let grant = secret();
        self.state.lock().unwrap().grant = Some(Grant {
            digest: digest(&grant),
            origin: origin.to_owned(),
            expires: now + GRANT_LIFETIME,
        });
        grant
    }

    pub(crate) fn awaits(&self, grant: &str, now: u64) -> bool {
        self.state
            .lock()
            .unwrap()
            .grant
            .as_ref()
            .is_some_and(|pending| pending.expires > now && pending.digest == digest(grant))
    }

    pub(crate) fn cancel_grant_except(&self, kept: &str) {
        let mut state = self.state.lock().unwrap();
        if state
            .grant
            .as_ref()
            .is_some_and(|grant| grant.origin != kept)
        {
            state.grant = None;
        }
    }

    pub(crate) fn cancel_grant(&self) {
        self.state.lock().unwrap().grant = None;
    }

    pub(crate) fn redeem(
        &self,
        grant: &str,
        origin: &str,
        label: String,
        now: u64,
    ) -> Result<(Device, String), Refused> {
        let mut state = self.state.lock().unwrap();
        let pending = state.grant.as_ref().ok_or(Refused::Unknown)?;
        if pending.digest != digest(grant) {
            return Err(Refused::Unknown);
        }
        if pending.origin != origin {
            return Err(Refused::WrongOrigin);
        }
        let pending = state.grant.take().ok_or(Refused::Unknown)?;
        if pending.expires <= now {
            return Err(Refused::Expired);
        }
        let token = secret();
        let digest = digest(&token);
        let device = Device {
            id: DeviceId(digest[..16].to_owned()),
            label,
            origin: pending.origin,
            digest,
            created: now,
            last_used: now,
            written: now,
        };
        state.devices.push(device.clone());
        Ok((device, token))
    }

    pub(crate) fn sign_in(&self, token: &str, origin: &str, now: u64) -> Option<(Signed, bool)> {
        let wanted = digest(token);
        let mut state = self.state.lock().unwrap();
        let device = state
            .devices
            .iter_mut()
            .find(|device| device.digest == wanted && device.origin == origin)
            .filter(|device| !device.expired(now))?;
        device.last_used = now;
        Some((
            Signed {
                device: device.id.clone(),
                expires: now + LIFETIME,
            },
            device.needs_save(),
        ))
    }

    pub(crate) fn holds(&self, device: &DeviceId, now: u64) -> bool {
        let state = self.state.lock().unwrap();
        state
            .devices
            .iter()
            .any(|kept| kept.id == *device && !kept.expired(now))
    }

    pub(crate) fn revoke(&self, device: &DeviceId) {
        self.forget(|kept| kept.id == *device);
    }

    pub(crate) fn revoke_all(&self) {
        self.forget(|_| true);
    }

    pub(crate) fn revoke_origins_except(&self, kept: &[&str]) -> bool {
        self.forget(|device| !kept.contains(&device.origin.as_str()))
    }

    fn forget(&self, revoked: impl Fn(&Device) -> bool) -> bool {
        let mut state = self.state.lock().unwrap();
        let before = state.devices.len();
        state.devices.retain(|kept| !revoked(kept));
        let removed = state.devices.len() != before;
        drop(state);
        if removed {
            self.revoked.send_modify(|count| *count += 1);
        }
        removed
    }

    pub(crate) fn revocations(&self) -> watch::Receiver<u64> {
        self.revoked.subscribe()
    }

    pub(crate) fn persist(&self) -> io::Result<()> {
        let _writing = self.write.lock().unwrap();
        self.persist_without(|_| false)
    }

    pub(crate) fn persist_last_use(&self) -> io::Result<()> {
        let _writing = self.write.lock().unwrap();
        // Another sign-in may have saved this visit while the writer was busy.
        let due = self
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .any(Device::needs_save);
        if !due {
            return Ok(());
        }
        self.persist_without(|_| false)
    }

    pub(crate) fn persist_replacing(&self, token: &str, origin: &str) -> io::Result<()> {
        let wanted = digest(token);
        let _writing = self.write.lock().unwrap();
        self.persist_without(|device| device.digest == wanted && device.origin == origin)
    }

    fn persist_without(&self, replaced: impl Fn(&Device) -> bool) -> io::Result<()> {
        let saved = {
            let state = self.state.lock().unwrap();
            Saved {
                devices: state
                    .devices
                    .iter()
                    .filter(|device| !replaced(device))
                    .cloned()
                    .collect(),
            }
        };
        let mut bytes = serde_json::to_vec_pretty(&saved).map_err(io::Error::other)?;
        bytes.push(b'\n');
        data_file::write_secret(&self.path, &bytes)?;
        {
            // Record the snapshot time even if a newer sign-in arrived during the write.
            let mut state = self.state.lock().unwrap();
            for row in saved.devices {
                if let Some(device) = state.devices.iter_mut().find(|device| device.id == row.id) {
                    device.written = row.last_used;
                }
            }
        }
        self.forget(&replaced);
        if let Some(folder) = self.path.parent()
            && let Err(error) = File::open(folder).and_then(|folder| folder.sync_all())
        {
            tracing::warn!(%error, "couldn't sync the folder holding paired devices");
        }
        Ok(())
    }
}

pub(crate) fn label(user_agent: &str) -> String {
    let browser = [
        ("Edg/", "Edge"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]
    .into_iter()
    .find(|(token, _)| user_agent.contains(token))
    .map_or("Browser", |(_, name)| name);
    let platform = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("Mac OS X", "Mac"),
        ("Windows", "Windows"),
        ("Linux", "Linux"),
    ]
    .into_iter()
    .find(|(token, _)| user_agent.contains(token))
    .map(|(_, name)| name);
    match platform {
        Some(platform) => format!("{browser} on {platform}"),
        None => browser.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const ORIGIN: &str = "http://127.0.0.1:47613";
    const NOW: u64 = 1_800_000_000;

    fn scratch() -> PathBuf {
        let mut random = [0; 8];
        getrandom::getrandom(&mut random).unwrap();
        let folder =
            std::env::temp_dir().join(format!("mira-remote-{:x}", u64::from_ne_bytes(random)));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn devices(folder: &Path) -> Devices {
        let lock = File::create(folder.join("remote.lock")).unwrap();
        Devices::load(folder.join("remote-devices.json"), lock, NOW).unwrap()
    }

    #[test]
    fn a_grant_pairs_one_device_on_its_own_origin_once() {
        let folder = scratch();
        let devices = devices(&folder);
        let grant = devices.grant(ORIGIN, NOW);

        assert_eq!(
            devices
                .redeem(&grant, "https://mac.tail.ts.net:8443", "Safari".into(), NOW)
                .unwrap_err(),
            Refused::WrongOrigin
        );
        let (device, token) = devices
            .redeem(&grant, ORIGIN, "Safari".into(), NOW + 1)
            .unwrap();
        assert_eq!(
            devices
                .redeem(&grant, ORIGIN, "Safari".into(), NOW + 2)
                .unwrap_err(),
            Refused::Unknown
        );

        let (signed, _) = devices.sign_in(&token, ORIGIN, NOW + 3).unwrap();
        assert_eq!(signed.device, device.id);
        assert!(
            devices
                .sign_in(&token, "https://mac.tail.ts.net:8443", NOW + 3)
                .is_none()
        );
        assert!(devices.sign_in(&grant, ORIGIN, NOW + 3).is_none());
    }

    #[test]
    fn a_grant_expires_after_five_minutes_and_a_new_one_replaces_it() {
        let folder = scratch();
        let devices = devices(&folder);
        let first = devices.grant(ORIGIN, NOW);
        let second = devices.grant(ORIGIN, NOW);
        assert_eq!(
            devices
                .redeem(&first, ORIGIN, "Safari".into(), NOW)
                .unwrap_err(),
            Refused::Unknown
        );
        assert_eq!(
            devices
                .redeem(&second, ORIGIN, "Safari".into(), NOW + GRANT_LIFETIME)
                .unwrap_err(),
            Refused::Expired
        );
    }

    #[test]
    fn a_device_expires_after_thirty_days_without_use() {
        let folder = scratch();
        let devices = devices(&folder);
        let grant = devices.grant(ORIGIN, NOW);
        let (_, token) = devices
            .redeem(&grant, ORIGIN, "Safari".into(), NOW)
            .unwrap();

        let used = NOW + LIFETIME;
        assert!(devices.sign_in(&token, ORIGIN, used).is_some());
        assert!(devices.sign_in(&token, ORIGIN, used + LIFETIME).is_some());
        assert!(
            devices
                .sign_in(&token, ORIGIN, used + 2 * LIFETIME + 1)
                .is_none()
        );
    }

    #[test]
    fn last_use_is_written_at_most_once_a_day() {
        let folder = scratch();
        let devices = devices(&folder);
        let grant = devices.grant(ORIGIN, NOW);
        let (_, token) = devices
            .redeem(&grant, ORIGIN, "Safari".into(), NOW)
            .unwrap();
        devices.persist().unwrap();

        assert!(!devices.sign_in(&token, ORIGIN, NOW + DAY - 1).unwrap().1);
        assert!(devices.sign_in(&token, ORIGIN, NOW + DAY).unwrap().1);
        devices.persist_last_use().unwrap();
        let _blocked = data_file::block_replacement(&devices.path);
        devices.persist_last_use().unwrap();
        assert!(!devices.sign_in(&token, ORIGIN, NOW + DAY + 1).unwrap().1);
    }

    #[test]
    fn a_failed_save_retries_on_the_next_sign_in_before_the_device_expires() {
        let folder = tempfile::tempdir().unwrap();
        let paired = devices(folder.path());
        let grant = paired.grant(ORIGIN, NOW);
        let (_, token) = paired.redeem(&grant, ORIGIN, "Safari".into(), NOW).unwrap();
        paired.persist().unwrap();

        let used = NOW + LIFETIME - DAY;
        let blocked = data_file::block_replacement(&paired.path);
        assert!(paired.sign_in(&token, ORIGIN, used).unwrap().1);
        assert!(paired.persist_last_use().is_err());
        drop(blocked);
        assert!(paired.sign_in(&token, ORIGIN, used + 1).unwrap().1);
        paired.persist_last_use().unwrap();
        drop(paired);

        let later = NOW + LIFETIME + DAY;
        let lock = File::create(folder.path().join("remote.lock")).unwrap();
        let reopened =
            Devices::load(folder.path().join("remote-devices.json"), lock, later).unwrap();
        assert!(reopened.sign_in(&token, ORIGIN, later).is_some());
    }

    #[test]
    fn paired_devices_survive_a_restart_and_revoked_ones_do_not() {
        let folder = scratch();
        let first = devices(&folder);
        let mut tokens = Vec::new();
        for _ in 0..2 {
            let grant = first.grant(ORIGIN, NOW);
            tokens.push(first.redeem(&grant, ORIGIN, "Safari".into(), NOW).unwrap());
        }
        first.revoke(&tokens[0].0.id);
        first.persist().unwrap();

        let reopened = devices(&folder);
        assert!(reopened.sign_in(&tokens[0].1, ORIGIN, NOW).is_none());
        assert!(reopened.sign_in(&tokens[1].1, ORIGIN, NOW).is_some());
        let mode = std::fs::metadata(folder.join("remote-devices.json"))
            .unwrap()
            .permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o600
        );
        let text = std::fs::read_to_string(folder.join("remote-devices.json")).unwrap();
        assert!(!text.contains(&tokens[1].1));
    }

    #[test]
    fn revoking_wakes_streams_and_revoke_all_clears_the_list() {
        let folder = scratch();
        let devices = devices(&folder);
        let grant = devices.grant(ORIGIN, NOW);
        let (device, token) = devices
            .redeem(&grant, ORIGIN, "Safari".into(), NOW)
            .unwrap();
        let mut revocations = devices.revocations();
        revocations.borrow_and_update();

        devices.revoke_all();

        assert!(revocations.has_changed().unwrap());
        assert!(!devices.holds(&device.id, NOW));
        assert!(devices.sign_in(&token, ORIGIN, NOW).is_none());
        assert!(devices.list(NOW).is_empty());
    }

    #[test]
    fn labels_name_the_browser_and_platform() {
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
        let chrome_mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let android = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
        assert_eq!(label(iphone), "Safari on iPhone");
        assert_eq!(label(chrome_mac), "Chrome on Mac");
        assert_eq!(label(android), "Chrome on Android");
        assert_eq!(label(""), "Browser");
    }
}
