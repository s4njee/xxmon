//! Bounded, anonymized recordings. A bundle contains one JSON file, never extracted paths.
use crate::{
    model::Missing,
    source::{MAX_READ, Request, Source},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
    sync::{Arc, Mutex},
};
const MAX_BUNDLE: u64 = 64 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub request: Request,
    pub responses: Vec<Result<Vec<u8>, Missing>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Bundle {
    pub schema: u32,
    pub platform: crate::platform::Platform,
    pub entries: Vec<Entry>,
    pub removed: BTreeMap<String, usize>,
}
#[derive(Default)]
struct State {
    entries: BTreeMap<Request, Vec<Result<Vec<u8>, Missing>>>,
    tokens: BTreeMap<String, String>,
    removed: BTreeMap<String, usize>,
}
pub struct Recording {
    inner: Arc<dyn Source>,
    state: Mutex<State>,
}
impl Recording {
    pub fn new(inner: Arc<dyn Source>) -> Self {
        Self {
            inner,
            state: Mutex::new(State::default()),
        }
    }
    pub fn bundle(&self) -> Bundle {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Bundle {
            schema: crate::model::SCHEMA,
            platform: self.inner.platform(),
            entries: state
                .entries
                .iter()
                .map(|(request, responses)| Entry {
                    request: request.clone(),
                    responses: responses.clone(),
                })
                .collect(),
            removed: state.removed.clone(),
        }
    }
}
impl Source for Recording {
    fn platform(&self) -> crate::platform::Platform {
        self.inner.platform()
    }
    fn read(&self, request: &Request) -> Result<Vec<u8>, Missing> {
        if !request.allowed() {
            return Err(Missing::Failed("capture refused non-hardware read".into()));
        }
        let response = self.inner.read(request);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let cleaned = match &response {
            Ok(bytes) => Ok(redact(request, bytes, &mut state)),
            // Native errors may include personal paths. Record the category and a fixed message.
            Err(Missing::Failed(_)) => Err(Missing::Failed(
                "hardware read failed during capture".into(),
            )),
            Err(error) => Err(error.clone()),
        };
        state
            .entries
            .entry(request.clone())
            .or_default()
            .push(cleaned);
        response
    }
}
fn redact(request: &Request, bytes: &[u8], state: &mut State) -> Vec<u8> {
    let descriptor = format!("{request:?}").to_ascii_lowercase();
    if ["serial", "uuid", "hostname", "username", "product_uuid"]
        .iter()
        .any(|s| descriptor.contains(s))
    {
        let key = String::from_utf8_lossy(bytes).trim().to_owned();
        return token(&key, "identifier", state).into_bytes();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    // Text dumps such as ARM /proc/cpuinfo and udev memory records can carry
    // serials even though the request's own filename is not an identity field.
    static FIELDS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let fields=FIELDS.get_or_init(||regex::Regex::new(r"(?im)^((?:E:)?(?:serial(?: number)?|uuid|hostname|username|ID_SERIAL(?:_SHORT)?|ID_FS_UUID|MEMORY_DEVICE_[0-9]+_SERIAL(?:_NUMBER)?)[ \t]*[:=][ \t]*)([^\r\n]+)").unwrap());
    let text = fields.replace_all(text, |m: &regex::Captures<'_>| {
        format!("{}{}", &m[1], token(m[2].trim(), "identifier", state))
    });
    static IDS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let regex = IDS.get_or_init(|| regex::Regex::new(r"(?i)\b(?:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|[0-9a-f]{2}(?::[0-9a-f]{2}){5})\b").unwrap());
    regex
        .replace_all(&text, |m: &regex::Captures<'_>| {
            token(&m[0], "uuid_or_mac", state)
        })
        .into_owned()
        .into_bytes()
}
fn token(value: &str, category: &str, state: &mut State) -> String {
    *state.removed.entry(category.into()).or_default() += 1;
    let next = state.tokens.len() + 1;
    state
        .tokens
        .entry(value.into())
        .or_insert_with(|| format!("ANON-{next:04}"))
        .clone()
}
impl Bundle {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BUNDLE {
            return Err("capture exceeds size limit".into());
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            let encoder = zstd::Encoder::new(file, 3).map_err(|e| e.to_string())?;
            let mut archive = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o600);
            header.set_mtime(0);
            header.set_cksum();
            archive
                .append_data(&mut header, "capture.json", bytes.as_slice())
                .map_err(|e| e.to_string())?;
            archive
                .into_inner()
                .map_err(|e| e.to_string())?
                .finish()
                .map_err(|e| e.to_string())?
                .flush()
                .map_err(|e| e.to_string())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let decoder = zstd::Decoder::new(std::fs::File::open(path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let mut archive = tar::Archive::new(decoder.take(MAX_BUNDLE + 4096));
        let mut entries = archive.entries().map_err(|e| e.to_string())?;
        let mut entry = entries
            .next()
            .ok_or("empty capture")?
            .map_err(|e| e.to_string())?;
        if entry.path().map_err(|e| e.to_string())?.as_ref() != Path::new("capture.json")
            || !entry.header().entry_type().is_file()
            || entry.size() > MAX_BUNDLE
        {
            return Err("invalid capture member".into());
        }
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        drop(entry);
        if entries.next().is_some() {
            return Err("unexpected capture member".into());
        }
        let bundle: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if bundle.schema != crate::model::SCHEMA {
            return Err(format!("unsupported capture schema {}", bundle.schema));
        }
        let mut seen = std::collections::BTreeSet::new();
        for entry in &bundle.entries {
            if !entry.request.allowed()
                || !seen.insert(entry.request.clone())
                || entry.responses.is_empty()
                || entry
                    .responses
                    .iter()
                    .any(|r| r.as_ref().is_ok_and(|b| b.len() as u64 > MAX_READ))
            {
                return Err("invalid capture read".into());
            }
        }
        Ok(bundle)
    }
}
pub struct Replay {
    bundle: Bundle,
    cursors: Mutex<BTreeMap<Request, usize>>,
}
impl Replay {
    pub fn new(bundle: Bundle) -> Self {
        Self {
            bundle,
            cursors: Mutex::new(BTreeMap::new()),
        }
    }
}
impl Source for Replay {
    fn platform(&self) -> crate::platform::Platform {
        self.bundle.platform
    }
    fn read(&self, request: &Request) -> Result<Vec<u8>, Missing> {
        let mut cursors = self.cursors.lock().unwrap_or_else(|e| e.into_inner());
        let index = cursors.entry(request.clone()).or_default();
        let entry = self
            .bundle
            .entries
            .iter()
            .find(|e| &e.request == request)
            .ok_or_else(|| Missing::Failed("read absent from capture".into()))?;
        // Static sources are cached; only the final recorded observation is retained after EOF.
        let result = entry.responses[(*index).min(entry.responses.len() - 1)].clone();
        *index = index.saturating_add(1);
        result
    }
}
