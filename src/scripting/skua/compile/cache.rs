use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use sha2::{Digest as _, Sha256};

use super::{Compiled, Halt, SourceStamp, parse};
use crate::{
    data_file,
    packages::dotnet,
    scripting::skua::{REQUIRED, Runner},
};

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

impl From<fs::Metadata> for Stamp {
    fn from(file: fs::Metadata) -> Self {
        Self {
            device: file.dev(),
            inode: file.ino(),
            changed: (file.ctime(), file.ctime_nsec()),
        }
    }
}

impl Stamp {
    fn update(&self, hash: &mut Sha256) {
        hash.update(self.device.to_le_bytes());
        hash.update(self.inode.to_le_bytes());
        hash.update(self.changed.0.to_le_bytes());
        hash.update(self.changed.1.to_le_bytes());
    }
}

fn verified_file(path: &Path, expected: &str) -> Result<fs::Metadata, Halt> {
    let mut file = fs::File::open(path).map_err(|_| Halt::changed())?;
    let before = file.metadata().map_err(|_| Halt::changed())?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(|_| Halt::changed())?;
    if hex::encode(hash.finalize()) != expected {
        return Err(Halt::changed());
    }
    Ok(before)
}

pub(in crate::scripting::skua) fn compiler_id(bundle: &Path) -> Result<String, Halt> {
    let host = bundle
        .join(dotnet::HOST)
        .symlink_metadata()
        .map_err(|_| Halt::unavailable())?;
    if !host.is_file() || host.len() == 0 {
        return Err(Halt::unavailable());
    }
    let mut inputs = BTreeMap::new();
    for entry in fs::read_dir(bundle.join("Resources")).map_err(|_| Halt::unavailable())? {
        let entry = entry.map_err(|_| Halt::unavailable())?;
        let name = entry.file_name();
        if !matches!(
            Path::new(&name).extension().and_then(OsStr::to_str),
            Some("dll")
        ) && !REQUIRED.iter().any(|required| name == *required)
        {
            continue;
        }
        let file = entry.metadata().map_err(|_| Halt::unavailable())?;
        if !file.is_file() || file.len() == 0 {
            return Err(Halt::unavailable());
        }
        inputs.insert(name, Stamp::from(file));
    }
    if REQUIRED
        .iter()
        .any(|name| !inputs.contains_key(OsStr::new(name)))
    {
        return Err(Halt::unavailable());
    }
    let mut hash = Sha256::new();
    hash.update(&dotnet::PIN.sha512);
    Stamp::from(host).update(&mut hash);
    for (name, stamp) in inputs {
        hash.update(name.as_encoded_bytes());
        hash.update([0]);
        stamp.update(&mut hash);
    }
    Ok(hex::encode(hash.finalize()))
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Request {
    pub(super) entry: PathBuf,
    pub(super) root: PathBuf,
    pub(super) packages: Vec<&'static str>,
    pub(super) cache: PathBuf,
    pub(super) runner: Runner,
    context: [u8; 32],
    record: PathBuf,
}

impl Request {
    pub(super) fn new(
        entry: &Path,
        root: &Path,
        packages: Vec<&'static str>,
        cache: PathBuf,
        runner: Runner,
    ) -> Result<Self, Halt> {
        let mut hash = Sha256::new();
        hash.update(&runner.identity);
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update([0]);
        if let Some(folder) = SourceStamp::read(root)? {
            hash.update(folder.target.as_os_str().as_encoded_bytes());
            hash.update(folder.identity.0.to_le_bytes());
            hash.update(folder.identity.1.to_le_bytes());
        }
        let key = hex::encode(Sha256::digest(entry.as_os_str().as_encoded_bytes()));
        Ok(Self {
            entry: entry.into(),
            root: root.into(),
            packages,
            record: cache.join(format!("launch-{key}")),
            cache,
            runner,
            context: hash.finalize().into(),
        })
    }

    pub(super) fn load(&self) -> Option<Compiled> {
        let record = fs::read_to_string(&self.record).ok()?;
        let (expected, output) = record.split_once('\n')?;
        let (compiled, _) = parse(output).ok()?;
        if compiled.outputs.is_empty()
            || compiled.source_hashes.is_empty()
            || compiled.unread.is_some()
            || !compiled.sources.contains_key(&self.entry)
            || self
                .signature(&compiled, output, SystemTime::now(), None)
                .ok()?
                != expected
        {
            return None;
        }
        for assembly in compiled.core.iter().chain([&compiled.assembly]) {
            let folder = assembly.parent()?;
            if fs::metadata(folder)
                .ok()?
                .modified()
                .ok()?
                .elapsed()
                .is_ok_and(|age| age >= Duration::from_secs(24 * 60 * 60))
            {
                fs::File::open(folder)
                    .ok()?
                    .set_modified(SystemTime::now())
                    .ok()?;
            }
        }
        Some(compiled)
    }

    pub(super) fn save(
        &self,
        compiled: &Compiled,
        output: &str,
        started: SystemTime,
    ) -> Result<(), Halt> {
        if compiled.outputs.is_empty() {
            for (path, target) in &compiled.sources {
                SourceStamp::checked(path, target.as_deref(), started)?;
            }
            return Ok(());
        }
        let mut verified = Vec::with_capacity(compiled.outputs.len());
        for (path, expected) in &compiled.outputs {
            if !path.starts_with(&self.cache) {
                return Err(Halt::changed());
            }
            verified.push(Stamp::from(verified_file(path, expected)?));
        }
        let signature = self.signature(compiled, output, started, Some(&verified))?;
        if compiled.unread.is_some() || !compiled.sources.contains_key(&self.entry) {
            return Ok(());
        }
        let _ = data_file::write(&self.record, format!("{signature}\n{output}").as_bytes());
        Ok(())
    }

    fn signature(
        &self,
        compiled: &Compiled,
        output: &str,
        started: SystemTime,
        verified: Option<&[Stamp]>,
    ) -> Result<String, Halt> {
        let mut hash = Sha256::new();
        hash.update(self.context);
        hash.update(self.entry.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(output);
        for (path, target) in &compiled.sources {
            let proof = match (verified, target) {
                (Some(_), Some(target)) => {
                    let digest = compiled.source_hashes.get(path).ok_or_else(Halt::changed)?;
                    Some(SourceStamp::new(
                        target.clone(),
                        verified_file(path, digest)?,
                    )?)
                }
                _ => None,
            };
            let file = SourceStamp::checked(path, target.as_deref(), started)?;
            if proof.is_some() && proof != file {
                return Err(Halt::changed());
            }
            hash.update(serde_json::to_vec(&file).map_err(|_| Halt::changed())?);
        }
        for assembly in compiled.core.iter().chain([&compiled.assembly]) {
            if !compiled.outputs.contains_key(assembly) {
                return Err(Halt::changed());
            }
        }
        for (index, path) in compiled.outputs.keys().enumerate() {
            let file = Stamp::from(fs::metadata(path).map_err(|_| Halt::changed())?);
            if verified.is_some_and(|before| file != before[index]) {
                return Err(Halt::changed());
            }
            file.update(&mut hash);
        }
        Ok(hex::encode(hash.finalize()))
    }
}

#[test]
fn protocol_v1_compiler_output_resolves_the_start_options() {
    use crate::script_inputs::{InputKind, Values};
    use serde_json::json;
    let v1 = crate::scripting::skua::tests::protocol();
    let (compiled, _) = parse(&v1["compiled"].to_string()).unwrap();
    let start = &v1["start"];
    assert_eq!(json!(compiled.assembly), start["assembly"]);
    assert_eq!(json!(compiled.core), start["core"]);
    assert_eq!(compiled.class, start["class"]);
    let hashes = compiled.source_hashes;
    for source in [
        Path::new("/Scripts/Trip.cs"),
        Path::new("/Scripts/CoreFarms.cs"),
    ] {
        assert_eq!(compiled.sources[source].as_deref(), Some(source));
        assert_eq!(hashes[source], "sha256");
    }
    assert_eq!(compiled.sources[Path::new("/Scripts/CoreBots.cs")], None);
    assert_eq!(compiled.outputs[&compiled.assembly], "sha256");
    assert_eq!(compiled.outputs[compiled.core.as_ref().unwrap()], "sha256");
    let inputs = &compiled.definition;
    let fields = inputs.fields();
    assert_eq!(fields[0].label, "Visits");
    assert_eq!(fields[0].description.as_deref(), Some("Number of visits"));
    assert!(matches!(
        fields[0].kind,
        InputKind::Number {
            integer: true,
            min: None,
            max: None,
            ..
        }
    ));
    assert!(matches!(
        fields[3].kind,
        InputKind::Number { integer: false, .. }
    ));
    assert_eq!(fields[4].group.as_deref(), Some("Return Trip"));
    assert_eq!(
        json!(inputs.resolve(&Values::new()).unwrap()),
        json!({
            "Count": 2, "Note": "", "Enabled": false, "Delay": 0.5, "Return_Trip:Start": "First Stop",
        })
    );
    assert_eq!(
        json!(
            inputs
                .resolve(start["options"].as_object().unwrap())
                .unwrap()
        ),
        start["options"]
    );
    assert_eq!(
        parse(&v1["compileError"].to_string()).unwrap_err(),
        "Couldn't compile Trip.cs.\nTrip.cs:2:8: #error: 'Missing name'"
    );
}
