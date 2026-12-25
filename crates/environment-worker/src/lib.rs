pub mod error;
pub mod live;

use fs2::FileExt;
use live::patch::json::{ClearScope, JsonPatch};
use live::patch::toml::TomlPatch;
use live::patch::{KeyPath, LivePatch};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use toml_edit::{Item, Table};

pub type Result<T> = std::result::Result<T, BridgeError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeError(pub &'static str);
impl From<std::io::Error> for BridgeError { fn from(_: std::io::Error) -> Self { Self("io_error") } }

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub mode: String,
    pub state_root: PathBuf,
    pub targets: Vec<Target>,
    pub profiles: Vec<Profile>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target { pub environment: String, pub tool: String, pub root: PathBuf }
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub group: String,
    pub name: String,
    pub tool: String,
    pub model: String,
    pub endpoint: String,
    pub key: String,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub request_id: String,
    pub operation: String,
    pub environment: Option<String>,
    pub tool: Option<String>,
    pub profile_id: Option<String>,
    pub expected_revision: Option<String>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State { profile_id: Option<String>, published_revision: Option<String> }
#[derive(Serialize, Deserialize)]
struct Journal { before: Option<Vec<u8>>, after: Option<Vec<u8>>, state: State }

pub struct Worker { manifest: Manifest }
fn revision(bytes: Option<&[u8]>) -> String {
    live::engine::digest(bytes).unwrap_or_else(|| "missing".into())
}
fn bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) if b.len() <= 1_000_000 => Ok(Some(b)),
        Ok(_) => Err(BridgeError("file_too_large")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn atomic(path: &Path, content: Option<&[u8]>) -> Result<()> {
    if let Some(data) = content {
        let mut staged = tempfile::NamedTempFile::new_in(path.parent().ok_or(BridgeError("invalid_path"))?)?;
        staged.write_all(data)?;
        staged.as_file().sync_all()?;
        staged.persist(path).map_err(|_| BridgeError("publish_failed"))?;
    } else if path.exists() { fs::remove_file(path)?; }
    Ok(())
}
fn json_file<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match bytes(path)? {
        Some(b) => serde_json::from_slice(&b).map_err(|_| BridgeError("invalid_state")),
        None => Ok(T::default()),
    }
}
fn json_write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    atomic(path, Some(&serde_json::to_vec(value).map_err(|_| BridgeError("encode_failed"))?))
}
fn no_links(path: &Path) -> Result<()> {
    for part in path.ancestors() {
        if let Ok(m) = fs::symlink_metadata(part) {
            if m.file_type().is_symlink() { return Err(BridgeError("linked_path")); }
            #[cfg(windows)] {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 { return Err(BridgeError("linked_path")); }
            }
        }
    }
    Ok(())
}
fn sandbox_root(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(BridgeError("invalid_root"));
    }
    if !path.components().any(|c| c.as_os_str().to_string_lossy().starts_with("brimdeck-lab-")) {
        return Err(BridgeError("sandbox_only"));
    }
    no_links(path)?;
    if !path.is_dir() { return Err(BridgeError("root_unavailable")); }
    Ok(())
}

impl Worker {
    pub fn new(manifest: Manifest) -> Result<Self> {
        if manifest.version != 1 || manifest.mode != "sandbox-v1" || manifest.targets.is_empty() {
            return Err(BridgeError("unsupported_manifest"));
        }
        sandbox_root(&manifest.state_root)?;
        let mut names = HashSet::new(); let mut roots: Vec<PathBuf> = Vec::new();
        for target in &manifest.targets {
            if !matches!(target.tool.as_str(), "claude" | "codex") || target.environment.is_empty()
                || !names.insert((target.environment.clone(), target.tool.clone())) {
                return Err(BridgeError("duplicate_or_invalid_target"));
            }
            sandbox_root(&target.root)?;
            let root = fs::canonicalize(&target.root)?;
            let root = PathBuf::from(root.to_string_lossy().to_lowercase());
            if roots.iter().any(|prior| root.starts_with(prior) || prior.starts_with(&root)) { return Err(BridgeError("overlapping_targets")); }
            roots.push(root);
        }
        let mut ids = HashSet::new();
        for p in &manifest.profiles {
            if !ids.insert(&p.id) || p.id.is_empty() || !matches!(p.tool.as_str(), "claude" | "codex")
                || !p.endpoint.starts_with("https://") || p.key.is_empty() || p.model.is_empty() {
                return Err(BridgeError("invalid_profile"));
            }
        }
        Ok(Self { manifest })
    }
    fn paths(&self, target: &Target) -> (PathBuf, PathBuf) {
        let key = revision(Some(format!("{}\0{}", target.environment, target.tool).as_bytes()));
        let file = target.root.join(if target.tool == "claude" { "settings.json" } else { "config.toml" });
        (file, self.manifest.state_root.join(key))
    }
    fn recover(&self, file: &Path, dir: &Path) -> Result<()> {
        let Some(data) = bytes(&dir.join("pending.json"))? else { return Ok(()); };
        let journal: Journal = serde_json::from_slice(&data).map_err(|_| BridgeError("invalid_journal"))?;
        let current = bytes(file)?;
        if current != journal.after {
            if current != journal.before { return Err(BridgeError("recovery_conflict")); }
            atomic(file, journal.after.as_deref())?;
        }
        json_write(&dir.join("state.json"), &journal.state)?;
        fs::remove_file(dir.join("pending.json"))?;
        Ok(())
    }
    pub fn dispatch(&self, request: &Request) -> Result<Value> {
        if request.version != 1 { return Err(BridgeError("unsupported_version")); }
        if request.request_id.is_empty() || request.request_id.len() > 100 { return Err(BridgeError("invalid_request_id")); }
        if request.operation == "catalog" {
            return Ok(json!({"mode":"sandbox-v1", "targets":self.manifest.targets.iter().map(|t| json!({"environment":t.environment,"tool":t.tool})).collect::<Vec<_>>(),
                "profiles":self.manifest.profiles.iter().map(|p| json!({"id":p.id,"group":p.group,"name":p.name,"tool":p.tool,"model":p.model})).collect::<Vec<_>>() }));
        }
        let target = self.manifest.targets.iter().find(|t| Some(&t.environment) == request.environment.as_ref() && Some(&t.tool) == request.tool.as_ref())
            .ok_or(BridgeError("unknown_target"))?;
        sandbox_root(&target.root)?; sandbox_root(&self.manifest.state_root)?;
        let (file, dir) = self.paths(target);
        no_links(&file)?; no_links(&dir)?;
        fs::create_dir_all(&dir)?;
        let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("operation.lock"))?;
        lock.lock_exclusive()?;
        self.recover(&file, &dir)?;
        let before = bytes(&file)?;
        let rev = revision(before.as_deref());
        let mut state: State = json_file(&dir.join("state.json"))?;
        if request.operation == "state" {
            return Ok(json!({"environment":target.environment,"tool":target.tool,"revision":rev,
                "profileId":if state.published_revision.as_deref() == Some(&rev) {state.profile_id.as_deref()} else {None},
                "externalChange":state.published_revision.is_some() && state.published_revision.as_deref()!=Some(&rev),
                "restartRequired":target.tool=="codex"}));
        }
        if !matches!(request.operation.as_str(), "switch" | "restore") { return Err(BridgeError("unknown_operation")); }
        if request.expected_revision.as_deref() != Some(&rev) { return Err(BridgeError("revision_conflict")); }
        let backup = dir.join("baseline.json");
        if !backup.exists() { json_write(&backup, &before)?; }
        let after = if request.operation == "restore" {
            serde_json::from_slice::<Option<Vec<u8>>>(&fs::read(&backup)?).map_err(|_| BridgeError("invalid_backup"))?
        } else {
            let profile = self.manifest.profiles.iter().find(|p| Some(&p.id)==request.profile_id.as_ref() && p.tool==target.tool)
                .ok_or(BridgeError("unknown_profile"))?;
            Some(project(&file, before.as_deref(), profile)?)
        };
        if bytes(&file)? != before { return Err(BridgeError("revision_conflict")); }
        state.profile_id = if request.operation == "restore" {None} else {request.profile_id.clone()};
        state.published_revision = Some(revision(after.as_deref()));
        json_write(&dir.join("pending.json"), &Journal{before, after:after.clone(), state:state.clone()})?;
        atomic(&file, after.as_deref())?;
        json_write(&dir.join("state.json"), &state)?;
        fs::remove_file(dir.join("pending.json"))?;
        Ok(json!({"environment":target.environment,"tool":target.tool,"profileId":state.profile_id,
            "revision":state.published_revision,"restartRequired":target.tool=="codex"}))
    }
}

fn project(path: &Path, before: Option<&[u8]>, p: &Profile) -> Result<Vec<u8>> {
    if p.tool == "claude" {
        let patch = JsonPatch {
            clear: vec![ClearScope{parent:KeyPath::root(),is_floor:live::floor::claude_floor_top}, ClearScope{parent:KeyPath::new(&["env"]),is_floor:live::floor::claude_floor_env}],
            set:vec![(KeyPath::new(&["env","ANTHROPIC_AUTH_TOKEN"]),json!(p.key)),
                (KeyPath::new(&["env","ANTHROPIC_BASE_URL"]),json!(p.endpoint)),(KeyPath::new(&["model"]),json!(p.model))],
            ..Default::default()
        };
        return patch.apply(path,before).map_err(|_|BridgeError("invalid_config"));
    }
    // The prototype supports ordinary direct API keys only. Reject active Codex
    // profiles/auth overrides rather than silently leaving another route active.
    let source = std::str::from_utf8(before.unwrap_or_default()).map_err(|_|BridgeError("invalid_config"))?;
    let doc = source.parse::<toml_edit::DocumentMut>().map_err(|_|BridgeError("invalid_config"))?;
    if doc.get("profile").is_some() || doc.get("forced_login_method").is_some() || doc.get("openai_base_url").is_some() {
        return Err(BridgeError("unsupported_config_override"));
    }
    let mut table = Table::new();
    for (key,value) in [("name",p.name.as_str()),("base_url",p.endpoint.as_str()),("wire_api","responses"),("experimental_bearer_token",p.key.as_str())] {
        table.insert(key,toml_edit::value(value));
    }
    table.insert("requires_openai_auth",toml_edit::value(false));
    let patch = TomlPatch{set:vec![(KeyPath::new(&["model"]),toml_edit::value(&p.model)),
        (KeyPath::new(&["model_provider"]),toml_edit::value("brimdeck-lab")),
        (KeyPath::new(&["model_providers","brimdeck-lab"]),Item::Table(table))],..Default::default()};
    patch.apply(path,before).map_err(|_|BridgeError("invalid_config"))
}

#[cfg(test)]
mod tests;
