//! Ownership of iPhones. Only a phone that this program created, with its
//! random name, model and runtime unchanged, may be used, stopped or deleted.
use super::tools::{Device, Devices, MODEL, listing};
use crate::{
    process::{Env, Failure, capture},
    viewer::random_hex,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::sleep;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Identity {
    name: String,
    runtime: String,
    udid: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Owner {
    /// Kept across sessions for one user.
    Saved,
    /// Deleted when the session ends.
    Temporary,
}

impl Owner {
    fn prefix(self) -> &'static str {
        match self {
            Self::Saved => "Whit Stories",
            Self::Temporary => "Whit Temporary",
        }
    }
}

/// One phone we asked for. The random name is reserved before the request,
/// so that a lost reply can be matched later.
#[derive(Debug)]
pub struct Phone {
    identity: Identity,
    owner: Owner,
    record: Option<PathBuf>,
}

/// Run simctl and hand back its trimmed output.
pub async fn simctl(env: &Env, args: &[&str], limit: u64) -> Result<String, Failure> {
    let mut command = env.command("xcrun");
    command.arg("simctl").args(args);
    let output = capture(command, Duration::from_secs(limit)).await?;
    Ok(output.stdout.trim().to_owned())
}

fn uuid(text: &str) -> Option<String> {
    let lengths = [8, 4, 4, 4, 12];
    let parts: Vec<_> = text.trim().split('-').collect();
    let valid = parts.len() == lengths.len()
        && parts.iter().zip(lengths).all(|(part, length)| {
            part.len() == length && part.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
    valid.then(|| text.trim().to_ascii_uppercase())
}

async fn inventory(env: &Env) -> Result<Devices> {
    // The service can briefly stop responding during shutdown. Repeat only
    // the read, without inferring anything from an empty response.
    for attempt in 0..3 {
        if attempt > 0 {
            say!("Retrying simctl list devices");
            sleep(Duration::from_secs(attempt)).await;
        }
        if let Some(devices) = listing::<Devices>(env, "devices").await
            && !devices.is_empty()
        {
            return Ok(devices);
        }
    }
    bail!("could not verify the Stories iPhone")
}

/// Keep the previous complete record until the new one is ready.
fn publish(path: &Path, value: &impl Serialize, exclusive: bool) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&mut file, value)?;
    if exclusive {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}

impl Phone {
    pub async fn create(
        env: &Env,
        owner: Owner,
        runtime: &str,
        record: Option<PathBuf>,
    ) -> Result<Self> {
        let phone = Self::reserve(owner, runtime, record)?;
        let name = phone.identity.name.clone();
        phone.request(env, &["create", &name, MODEL, runtime]).await
    }

    fn reserve(owner: Owner, runtime: &str, record: Option<PathBuf>) -> Result<Self> {
        let identity = Identity {
            name: format!("{} {}", owner.prefix(), random_hex(16)?),
            runtime: runtime.to_owned(),
            udid: None,
        };
        if let Some(path) = &record {
            publish(path, &identity, true)?;
        }
        Ok(Self {
            identity,
            owner,
            record,
        })
    }

    fn load(path: &Path) -> Result<Option<Self>> {
        let text = match fs::read_to_string(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text?,
        };
        let identity = serde_json::from_str(&text).context("unreadable iPhone record")?;
        Ok(Some(Self {
            identity,
            owner: Owner::Saved,
            record: Some(path.to_owned()),
        }))
    }

    /// Never repeat a request that creates a phone. If the reply is lost, look
    /// for the reserved name once, then clean up a phone nobody will use.
    async fn request(mut self, env: &Env, args: &[&str]) -> Result<Self> {
        let reply = simctl(env, args, 90).await;
        match reply.as_deref().map(uuid) {
            Ok(Some(udid)) => {
                self.identity.udid = Some(udid);
                self.save()?;
                Ok(self)
            }
            _ => {
                say!(
                    "Checking for an incomplete {} of {}",
                    args[0],
                    self.identity.name
                );
                let error = match reply {
                    Err(error) => {
                        anyhow::Error::from(error).context(format!("simctl {} failed", args[0]))
                    }
                    Ok(text) => anyhow::anyhow!("unexpected reply to simctl {}: {text:?}", args[0]),
                };
                if self.recover(env).await? && self.record.is_none() {
                    self.delete(env).await?;
                }
                Err(error)
            }
        }
    }

    fn save(&self) -> Result<()> {
        match &self.record {
            Some(path) => publish(path, &self.identity, false),
            None => Ok(()),
        }
    }

    /// Find the phone behind a pending request. False if none was created.
    async fn recover(&mut self, env: &Env) -> Result<bool> {
        self.check_name()?;
        let devices = inventory(env).await?;
        let matches: Vec<&Device> = devices
            .get(&self.identity.runtime)
            .into_iter()
            .flatten()
            .filter(|device| {
                device.name == self.identity.name && device.model.as_deref() == Some(MODEL)
            })
            .collect();
        ensure!(
            matches.len() < 2,
            "ambiguous pending iPhone {}",
            self.identity.name
        );
        let Some(device) = matches.first() else {
            return Ok(false);
        };
        self.identity.udid = Some(uuid(&device.udid).context("invalid iPhone UDID")?);
        self.save()?;
        Ok(true)
    }

    fn check_name(&self) -> Result<()> {
        let valid = self
            .identity
            .name
            .strip_prefix(self.owner.prefix())
            .and_then(|rest| rest.strip_prefix(' '))
            .is_some_and(|id| {
                id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            });
        ensure!(
            valid,
            "not an iPhone created by Stories: {:?}",
            self.identity.name
        );
        Ok(())
    }

    pub fn udid(&self) -> Result<&str> {
        self.identity
            .udid
            .as_deref()
            .context("the iPhone was never created")
    }

    /// The current state, or None once the phone is gone. A name, alias or
    /// UDID alone is never enough.
    async fn state(&self, env: &Env) -> Result<Option<String>> {
        self.check_name()?;
        let udid = self.udid()?;
        ensure!(uuid(udid).as_deref() == Some(udid), "invalid iPhone UDID");
        for (runtime, devices) in inventory(env).await? {
            for device in devices {
                if device.udid.eq_ignore_ascii_case(udid) {
                    let ours = runtime == self.identity.runtime
                        && device.name == self.identity.name
                        && device.model.as_deref().is_none_or(|model| model == MODEL);
                    ensure!(ours, "refusing to use mismatched iPhone {udid}");
                    return Ok(Some(device.state));
                }
            }
        }
        Ok(None)
    }

    pub async fn expect(&self, env: &Env, state: &str) -> Result<String> {
        let actual = self.state(env).await?;
        let udid = self.udid()?;
        ensure!(
            actual.as_deref() == Some(state),
            "iPhone {udid} is {}, expected {state}",
            actual.as_deref().unwrap_or("missing")
        );
        Ok(udid.to_owned())
    }

    /// Stop and delete the phone, and confirm that it is gone.
    pub async fn delete(&mut self, env: &Env) -> Result<()> {
        if self.identity.udid.is_none() && !self.recover(env).await? {
            return Ok(());
        }
        let udid = self.udid()?.to_owned();
        let state = self.state(env).await?;
        // The service can lose a reply. Verify the result before going on.
        if state.as_deref().is_some_and(|state| state != "Shutdown")
            && let Err(error) = simctl(env, &["shutdown", &udid], 90).await
        {
            let state = self.state(env).await?;
            if state.is_some_and(|state| state != "Shutdown") {
                return Err(error).context("simctl shutdown failed");
            }
        }
        if state.is_some() {
            if let Err(error) = simctl(env, &["delete", &udid], 90).await {
                say!("Checking for an incomplete deletion of {udid}: {error}");
            }
            ensure!(
                self.state(env).await?.is_none(),
                "iPhone {udid} is still present"
            );
        }
        Ok(())
    }
}

/// The exact app container of one installation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Container {
    udid: String,
    docs: PathBuf,
    device: u64,
    inode: u64,
}

impl Container {
    pub fn read(udid: &str, docs: &Path) -> Result<Self> {
        let info = fs::symlink_metadata(docs).context("missing app container")?;
        ensure!(
            docs.is_absolute() && info.is_dir() && docs.ends_with("Documents"),
            "invalid app container {}",
            docs.display()
        );
        Ok(Self {
            udid: udid.to_owned(),
            docs: docs.canonicalize()?,
            device: info.dev(),
            inode: info.ino(),
        })
    }

    pub fn docs(&self) -> &Path {
        &self.docs
    }

    pub fn unchanged(&self, udid: &str) -> Result<()> {
        ensure!(
            Self::read(udid, &self.docs)? == *self,
            "the app container changed"
        );
        Ok(())
    }
}

/// Files that belong to one running app. Leave everything else alone.
pub fn clear_session(docs: &Path) -> Result<()> {
    for name in [
        "switch",
        "session.txt",
        "stories.json",
        "geometry.txt",
        "touches.csv",
        "pressed.txt",
        "guest.csv",
    ] {
        match fs::remove_file(docs.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

/// A hash over file contents and the settings that shaped a build.
pub fn digest(dir: &Path, names: &[&str], inputs: &[&str]) -> Result<String> {
    let mut hash = Sha256::new();
    for input in inputs {
        hash.update((input.len() as u64).to_le_bytes());
        hash.update(input);
    }
    for name in names {
        let data = fs::read(dir.join(name)).with_context(|| format!("reading {name}"))?;
        hash.update(Sha256::digest(data));
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// The installation that the saved iPhone held when it was last shut down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub inputs: String,
    pub container: Container,
    pub app: String,
}

/// The one phone kept for this user. Holding this holds its lock.
pub struct Saved {
    root: PathBuf,
    _lock: File,
}

impl Saved {
    pub async fn open(env: &Env) -> Result<Self> {
        let root = match env.path("WHIT_STORIES_IOS_CACHE") {
            Some(base) => {
                ensure!(
                    base.is_absolute() && !base.is_symlink(),
                    "expected an absolute, private WHIT_STORIES_IOS_CACHE"
                );
                base.join("whit-stories-ios")
            }
            None => env
                .home()
                .context("no home directory")?
                .join("Library/Application Support/whit/stories/ios"),
        };
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)?;
        let info = fs::symlink_metadata(&root)?;
        ensure!(
            info.is_dir()
                && info.uid() == rustix::process::getuid().as_raw()
                && info.mode() & 0o077 == 0,
            "expected a private directory: {}",
            root.display()
        );
        // Keep the same lock inode even when removing the phone.
        let lock = File::options()
            .create(true)
            .append(true)
            .open(root.join("lock"))?;
        // A process that is just starting shares our open files for a moment,
        // so a lock can outlive its owner by a few milliseconds.
        for attempt in 0.. {
            if lock.try_lock().is_ok() {
                break;
            }
            ensure!(
                attempt < 10,
                "the Stories iPhone is in use. Stop the other viewer or use --fresh"
            );
            sleep(Duration::from_millis(50)).await;
        }
        Ok(Self { root, _lock: lock })
    }

    pub fn dir(&self) -> &Path {
        &self.root
    }

    /// The stopped phone for this runtime. Creates one if there is none, and
    /// replaces one with another runtime. No runtime only removes it.
    pub async fn select(&self, env: &Env, runtime: Option<&str>) -> Result<Option<Phone>> {
        let record = self.root.join("seed.json");
        if let Some(mut phone) = Phone::load(&record)? {
            let pending = phone.identity.udid.is_none();
            let exists = !pending || phone.recover(env).await?;
            let state = if exists {
                phone.state(env).await?
            } else {
                None
            };
            match state.as_deref() {
                Some("Shutdown") => {
                    if !pending && runtime == Some(&*phone.identity.runtime) {
                        return Ok(Some(phone));
                    }
                    phone.delete(env).await?;
                    say!("Removed Stories iPhone {}", phone.udid()?);
                }
                Some(state) => bail!(
                    "Stories iPhone {} is {state}. Shut it down or use --fresh",
                    phone.udid()?
                ),
                None => {}
            }
            self.forget_manifest()?;
            fs::remove_file(&record)?;
        }
        match runtime {
            Some(runtime) => Phone::create(env, Owner::Saved, runtime, Some(record))
                .await
                .map(Some),
            None => Ok(None),
        }
    }

    /// Take the last manifest if it matches. A failed launch cannot hand off a
    /// reusable app, because only a verified shutdown writes another one.
    pub fn take_manifest(&self, inputs: &str) -> Result<Option<Manifest>> {
        let text = fs::read_to_string(self.root.join("fixture.json"));
        self.forget_manifest()?;
        let manifest = text
            .ok()
            .and_then(|text| serde_json::from_str::<Manifest>(&text).ok());
        Ok(manifest.filter(|manifest| manifest.inputs == inputs))
    }

    pub fn keep_manifest(&self, manifest: &Manifest) -> Result<()> {
        publish(&self.root.join("fixture.json"), manifest, false)
    }

    fn forget_manifest(&self) -> Result<()> {
        match fs::remove_file(self.root.join("fixture.json")) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Delete the phone and everything built for it.
    pub async fn clean(&self, env: &Env) -> Result<()> {
        self.select(env, None).await?;
        super::host::forget(&self.root)
    }
}

#[cfg(test)]
mod tests;
