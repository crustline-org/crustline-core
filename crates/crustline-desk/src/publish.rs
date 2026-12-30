//! Hands the list to `crust-release`, which signs it, and brings it to all places in
//! which players look. The desk itself never sees a key.
//!
//! One place is enough for players, so the others may be away. They get the list later,
//! because the desk compares all of them whenever it looks.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use crustline_approved::{Approved, Key};
use crustline_client::hub::HubClient;
use crustline_core::picture::{Picture, PictureHash, Size};
use crustline_core::record::Network;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Mutex;
use tokio::task::JoinSet;

use crate::book::List;
use crate::storage::Storage;

/// The newest signed list, in the directory of the desk and in the storage.
const FILE: &str = "approved.json";
/// Its pictures beside it. The name of each file is its SHA-256.
const PICTURES: &str = "published";
/// The same in the storage.
const FOLDER: &str = "pictures/";
/// A Hub answers questions about so many at once.
const MAX_PICTURES: usize = 64;

pub struct Publisher {
    /// The program that signs, usually `crust-release`.
    pub signer: PathBuf,
    /// Such as `tpm:servers`.
    pub key: String,
    /// Whose signatures launchers accept.
    pub owners: Vec<Key>,
    pub network: Network,
    /// Where players find the pictures, such as the address of a CDN.
    pub pictures: Vec<String>,
    pub directory: PathBuf,
    places: Vec<(String, Arc<Place>)>,
    known: Mutex<Known>,
}

pub enum Place {
    Hub(HubClient),
    /// The reason if it cannot be used.
    Storage(Result<Storage, String>),
}

#[derive(Default)]
struct Known {
    list: Option<Approved>,
    /// Why a place does not have it, by the order of the places.
    problems: Vec<Option<String>>,
    /// Whether some place has answered since the start, so that the list is the last.
    is_sure: bool,
}

/// What players have now, or get within a few minutes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub version: u64,
    #[serde(flatten)]
    pub list: List,
}

/// Whether one place has the published list.
#[derive(Clone, Debug, Serialize)]
pub struct PlaceState {
    pub name: String,
    pub problem: Option<String>,
}

type Pictures = BTreeMap<String, Vec<u8>>;

pub struct Options {
    pub signer: PathBuf,
    pub key: String,
    pub owners: Vec<Key>,
    pub network: Network,
    pub pictures: Vec<String>,
    pub directory: PathBuf,
    /// With the names under which the page shows them.
    pub places: Vec<(String, Place)>,
    /// A signed list to begin with, if there is no newer one.
    pub first: Option<Vec<u8>>,
}

impl Publisher {
    pub fn new(options: Options) -> Result<Self> {
        let folder = options.directory.join(PICTURES);
        fs::create_dir_all(&folder).with_context(|| format!("cannot use {}", folder.display()))?;
        let places = options.places.into_iter();
        let publisher = Self {
            signer: options.signer,
            key: options.key,
            owners: options.owners,
            network: options.network,
            pictures: options.pictures,
            directory: options.directory,
            places: places
                .map(|(name, place)| (name, Arc::new(place)))
                .collect(),
            known: Mutex::default(),
        };
        let mut known = Known::default();
        if let Some(first) = &options.first {
            let first = publisher.read(first);
            known.list = Some(first.context("the list to begin with")?);
        }
        match fs::read(publisher.file()) {
            // It is only a copy, so a damaged one does no harm.
            Ok(kept) => publisher.adopt(&mut known, &kept)?,
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("cannot read the published list"),
        };
        Ok(Self {
            known: Mutex::new(known),
            ..publisher
        })
    }

    fn file(&self) -> PathBuf {
        self.directory.join(FILE)
    }

    fn read(&self, file: &[u8]) -> Result<Approved> {
        Approved::read(file, &self.owners, self.network)
    }

    /// Takes a list if it is newer. Returns whether anybody may believe it.
    fn adopt(&self, known: &mut Known, file: &[u8]) -> Result<bool> {
        let Ok(list) = self.read(file) else {
            return Ok(false);
        };
        if known
            .list
            .as_ref()
            .is_none_or(|old| old.version < list.version)
        {
            known.list = Some(list);
        }
        Ok(true)
    }

    pub async fn published(&self) -> Result<Option<Published>> {
        let known = self.known.lock().await;
        known.list.as_ref().map(Approved::content).transpose()
    }

    pub async fn places(&self) -> Vec<PlaceState> {
        let known = self.known.lock().await;
        let places = self.places.iter().enumerate();
        let places = places.map(|(number, (name, _))| PlaceState {
            name: name.clone(),
            problem: known.problems.get(number).cloned().flatten(),
        });
        places.collect()
    }

    /// One that players have already. `hash` has 64 hexadecimal digits.
    pub fn picture(&self, hash: &str) -> Option<Vec<u8>> {
        fs::read(self.directory.join(PICTURES).join(hash)).ok()
    }

    /// Looks what the places have, and brings the newest list to those without it.
    pub async fn update(&self) -> Result<()> {
        let mut known = self.known.lock().await;
        self.look(&mut known).await?;
        self.spread(&mut known).await
    }

    /// Keeps the newest list that any place has.
    async fn look(&self, known: &mut Known) -> Result<()> {
        let mut tasks = JoinSet::new();
        for (_, place) in &self.places {
            let place = place.clone();
            tasks.spawn(async move { place.list().await });
        }
        while let Some(answer) = tasks.join_next().await {
            if let Ok(answer) = answer? {
                known.is_sure = true;
                if let Some(file) = answer {
                    self.adopt(known, &file)?;
                }
            }
        }
        let Some(list) = &known.list else {
            return Ok(());
        };
        // Those of servers that nobody has decided about here are only at the places.
        for hash in list.pictures() {
            let name = hex::encode(hash);
            if self.picture(&name).is_some() {
                continue;
            }
            for (_, place) in &self.places {
                if let Some(picture) = place.picture(PictureHash(hash)).await {
                    self.keep_picture(&name, picture.bytes())?;
                    break;
                }
            }
        }
        Ok(())
    }

    fn keep_picture(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.directory.join(PICTURES).join(name);
        fs::write(path, bytes).context("cannot write the pictures")
    }

    /// Fails only if no place has the list afterwards.
    async fn spread(&self, known: &mut Known) -> Result<()> {
        let Some(list) = &known.list else {
            known.problems.clear();
            return Ok(());
        };
        if !fs::read(self.file()).is_ok_and(|kept| kept == list.file()) {
            fs::write(self.file(), list.file()).context("cannot write the published list")?;
        }
        let wanted: BTreeSet<_> = list.pictures().iter().map(hex::encode).collect();
        let pictures = wanted
            .iter()
            .filter_map(|name| Some((name.clone(), self.picture(name)?)));
        let pictures: Arc<Pictures> = Arc::new(pictures.collect());
        let mut tasks = JoinSet::new();
        for (number, (_, place)) in self.places.iter().enumerate() {
            let (place, list, pictures) = (place.clone(), list.clone(), pictures.clone());
            tasks.spawn(async move { (number, place.give(&list, &pictures).await) });
        }
        let mut problems = vec![None; self.places.len()];
        while let Some(answer) = tasks.join_next().await {
            let (number, result) = answer?;
            problems[number] = result.err().map(|error| format!("{error:#}"));
        }
        for file in fs::read_dir(self.directory.join(PICTURES))? {
            let file = file?;
            if !wanted.contains(&*file.file_name().to_string_lossy()) {
                fs::remove_file(file.path())?;
            }
        }
        let is_nowhere = !problems.is_empty() && problems.iter().all(Option::is_some);
        let first = problems.first().cloned().flatten().unwrap_or_default();
        known.problems = problems;
        ensure!(
            !is_nowhere,
            "no place has taken the list, and the desk tries again when it asks the Hubs: {first}"
        );
        Ok(())
    }

    /// Signs this list and brings it to the places. `seen` is the list that the owner
    /// compared it with, and `pictures` has all that the list names, by their hashes.
    /// Without a signature, nothing changes.
    pub async fn publish(
        &self,
        list: &List,
        pictures: &Pictures,
        seen: &Option<Published>,
    ) -> Result<()> {
        let mut known = self.known.lock().await;
        self.look(&mut known).await?;
        // Without the last list, servers that nobody has decided about here would be lost.
        ensure!(
            known.is_sure,
            "no place answers, so nobody knows the present list"
        );
        let present = known.list.as_ref().map(Approved::content::<Published>);
        ensure!(
            present.transpose()? == *seen,
            "the published list has changed in the meantime"
        );
        let signed = self.sign(list, known.list.as_ref()).await?;
        for (name, bytes) in pictures {
            self.keep_picture(name, bytes)?;
        }
        known.list = Some(signed);
        self.spread(&mut known).await
    }

    async fn sign(&self, list: &List, present: Option<&Approved>) -> Result<Approved> {
        let servers = self.directory.join("servers.json");
        fs::write(&servers, serde_json::to_vec_pretty(list)?)
            .context("cannot write the servers")?;
        // The program reads the present version from there.
        let out = self.directory.join("new-approved.json");
        match present {
            Some(present) => fs::write(&out, present.file()),
            None => match fs::remove_file(&out) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        }
        .context("cannot write the present list")?;
        let mut signer = Command::new(&self.signer);
        signer.arg("approve").arg(&servers);
        let network = hex::encode(self.network.0);
        signer.args(["--network", &network, "--key", &self.key, "--yes"]);
        for folder in &self.pictures {
            signer.args(["--pictures", folder]);
        }
        signer.arg("--out").arg(&out);
        // On Windows, Python cannot print every name into a pipe without this.
        signer.env("PYTHONIOENCODING", "utf-8");
        run(signer).await?;
        let signed = fs::read(&out).context("nothing was signed")?;
        let signed = self.read(&signed)?;
        ensure!(
            signed.content::<Published>()?.list == *list,
            "another list was signed"
        );
        ensure!(
            present.is_none_or(|present| present.version < signed.version),
            "nothing was signed"
        );
        Ok(signed)
    }
}

impl Place {
    /// What it has now. Not verified.
    async fn list(&self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Hub(hub) => hub.approved().await,
            Self::Storage(Ok(storage)) => storage.read(FILE).await,
            Self::Storage(Err(problem)) => bail!("{problem}"),
        }
    }

    async fn picture(&self, hash: PictureHash) -> Option<Picture> {
        let picture = match self {
            Self::Hub(hub) => hub.picture(hash, Size::Screen).await.ok()??,
            Self::Storage(storage) => {
                let path = format!("{FOLDER}{}", hex::encode(hash.0));
                let bytes = storage.as_ref().ok()?.read(&path).await.ok()??;
                Picture::new(bytes, Size::Screen).ok()?
            }
        };
        (picture.hash() == hash).then_some(picture)
    }

    /// Harmless if it has everything already.
    async fn give(&self, list: &Approved, pictures: &Pictures) -> Result<()> {
        match self {
            Self::Hub(hub) => {
                // A Hub takes only pictures that its list names.
                let answer = hub.give_approved(list.file()).await?;
                let answer = answer.context("it does not carry the list")?;
                ensure!(answer != "unwanted", "it does not accept the signature");
                let pictures = pictures.values();
                let pictures = pictures.map(|bytes| Picture::new(bytes.clone(), Size::Screen));
                let pictures: Vec<_> = pictures.filter_map(Result::ok).collect();
                for some in pictures.chunks(MAX_PICTURES) {
                    hub.give_pictures(some).await?;
                }
            }
            Self::Storage(Ok(storage)) => {
                let present: BTreeSet<_> = storage.names(FOLDER).await?.into_iter().collect();
                for (name, bytes) in pictures {
                    if !present.contains(name) {
                        let path = format!("{FOLDER}{name}");
                        storage.write(&path, bytes.clone()).await?;
                    }
                }
                // Last, so that players never get a list whose pictures are missing.
                if storage.read(FILE).await?.as_deref() != Some(list.file()) {
                    storage.write(FILE, list.file().into()).await?;
                }
                let wanted = list.pictures();
                let wanted: BTreeSet<_> = wanted.iter().map(hex::encode).collect();
                for name in present.difference(&wanted) {
                    storage.delete(&format!("{FOLDER}{name}")).await?;
                }
            }
            Self::Storage(Err(problem)) => bail!("{problem}"),
        }
        Ok(())
    }
}

pub(crate) async fn run(mut command: Command) -> Result<String> {
    let name = command.as_std().get_program().to_owned();
    let name = Path::new(&name)
        .file_name()
        .unwrap_or(OsStr::new(""))
        .to_owned();
    let name = name.to_string_lossy();
    command
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = command.output().await;
    let output = output.with_context(|| format!("cannot start {name}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        bail!("{name}: {}", text.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
