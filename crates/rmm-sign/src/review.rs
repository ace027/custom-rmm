//! `rmm-sign review`: read a signing request exported by the server, show
//! exactly what would be signed, and sign it.
//!
//! The request file is hostile input. The action shown is decoded from the
//! bytes that get signed, always in full; the previous version is only used
//! for an extra diff, and only once it verifies against the roots pinned in
//! the local trust file.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use rmm_recipe::definition::{Arg, Definition, TYPE_DEFINITION};
use rmm_recipe::validate::{BLOCKS, SCRIPT_BLOCK, validate_definition};
use rmm_trust::docs::Role;
use rmm_trust::envelope::Envelope;
use rmm_trust::keys::PublicKey;
use rmm_trust::sign::sign_envelope;
use rmm_trust::verify::{DocKind, FixedClock, MemorySeqStore, SeqStore, TrustStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::{Backend, confirm, now_unix, open_backend, parse_hex32, unified_diff, write_out};
use crate::file_backend::FileError;

/// Format marker of a signing request file.
const REQUEST_FORMAT: &str = "rmm.signing-request/1";

/// Arguments of `review`.
pub struct ReviewArgs {
    pub request: PathBuf,
    pub trust: PathBuf,
    pub backend: Backend,
    pub expect_key_id: Option<String>,
    pub out: PathBuf,
    pub force: bool,
}

/// The file exported by the server; byte fields are hex.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    format: String,
    payload: String,
    previous: Option<String>,
    manifest: Option<String>,
}

/// The signer's own record of what it trusts, kept on this computer.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustFile {
    /// Root public keys (hex).
    roots: Vec<String>,
    /// Root signatures a manifest needs.
    root_threshold: u8,
    /// Highest manifest sequence seen, so an older one is refused.
    #[serde(default)]
    manifest_seq: u64,
    /// Payload hash (hex) of that manifest.
    #[serde(default)]
    manifest_id: Option<String>,
}

impl TrustFile {
    fn root_keys(&self) -> Result<Vec<PublicKey>> {
        if self.roots.is_empty() || self.root_threshold == 0 {
            bail!("the trust file needs at least one root and a root threshold of 1 or more");
        }
        self.roots
            .iter()
            .map(|r| {
                PublicKey::from_bytes(&parse_hex32("root key", r)?)
                    .map_err(|e| anyhow!("invalid root key {r}: {e}"))
            })
            .collect()
    }

    fn save(&self, path: &Path, force: bool) -> Result<()> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        write_out(path, text.as_bytes(), force)
    }
}

/// Create the local trust file from root public keys.
pub fn pin(roots: Vec<String>, root_threshold: u8, out: &Path) -> Result<()> {
    let file = TrustFile {
        roots,
        root_threshold,
        manifest_seq: 0,
        manifest_id: None,
    };
    file.root_keys()?;
    file.save(out, false)?;
    println!("wrote {}", out.display());
    Ok(())
}

/// Verify the manifest against the pinned roots, refusing one older than any
/// seen before, and remember it.
fn load_manifest(file: &mut TrustFile, path: &Path, env: &[u8], now: u64) -> Result<TrustStore> {
    let mut seqs = MemorySeqStore::new();
    if let Some(id) = &file.manifest_id {
        let id = parse_hex32("manifest_id", id)?;
        seqs.put(DocKind::Manifest, file.manifest_seq, id);
    }
    let mut store = TrustStore::new(file.root_keys()?, file.root_threshold);
    store
        .apply_manifest(env, &FixedClock(now), &mut seqs)
        .map_err(|e| anyhow!("{e}"))?;
    if let Some((seq, id)) = seqs.get(DocKind::Manifest) {
        let id = hex::encode(id);
        if file.manifest_id.as_ref() != Some(&id) {
            file.manifest_seq = seq;
            file.manifest_id = Some(id);
            file.save(path, true)?;
        }
    }
    Ok(store)
}

/// The previous version, if it is genuinely an earlier version of `def`.
fn check_previous(
    store: &TrustStore,
    env: &str,
    def: &Definition,
    now: u64,
) -> Result<(Definition, String)> {
    let env = Envelope::from_bytes(&hex::decode(env)?).map_err(|e| anyhow!("{e}"))?;
    if env.r#type != TYPE_DEFINITION {
        bail!("it is not a definition");
    }
    store
        .verify_role(&env, Role::Catalog, now)
        .map_err(|e| anyhow!("{e}"))?;
    let prev = Definition::from_envelope_payload(&env.payload.0).map_err(|e| anyhow!("{e}"))?;
    if prev.id != def.id {
        bail!("it is a different action");
    }
    if prev.version >= def.version {
        bail!("it is not an earlier version");
    }
    Ok((prev, hex::encode(env.content_id())))
}

/// Run `review`.
pub fn review(a: &ReviewArgs) -> Result<()> {
    if a.out.exists() && !a.force {
        return Err(FileError::Exists(a.out.clone()).into());
    }
    let read = |p: &Path| {
        std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))
    };
    let mut trust: TrustFile = serde_json::from_str(&read(&a.trust)?)
        .with_context(|| format!("{} is not a trust file", a.trust.display()))?;
    trust.root_keys()?;
    let req: Request = serde_json::from_str(&read(&a.request)?)
        .with_context(|| format!("{} is not a signing request", a.request.display()))?;
    if req.format != REQUEST_FORMAT {
        bail!("unsupported signing request format {:?}", req.format);
    }
    let payload = hex::decode(&req.payload).context("payload is not valid hex")?;
    let def = Definition::from_envelope_payload(&payload)
        .map_err(|e| anyhow!("refusing to sign: {e}"))?;
    validate_definition(&def, BLOCKS).map_err(|e| anyhow!("refusing to sign: {e}"))?;

    let now = now_unix()?;
    let store = match &req.manifest {
        None => Err(anyhow!("the request carries no manifest")),
        Some(m) => hex::decode(m)
            .context("manifest is not valid hex")
            .and_then(|env| load_manifest(&mut trust, &a.trust, &env, now)),
    };

    let full = render(&def)?;
    eprintln!("Full action to be signed:\n\n{full}");
    if def.platforms.is_empty() {
        eprintln!("WARNING: no platforms are listed, so any device may run this action.");
    }
    if def.description.is_empty() {
        eprintln!("WARNING: no description, so technicians will not see what this action does.");
    }
    for note in script_notes(&def) {
        eprintln!("{note}");
    }
    match (&store, &req.previous) {
        (Err(e), _) => eprintln!(
            "WARNING: trust manifest not accepted: {}",
            shown(&format!("{e:#}"))
        ),
        (Ok(_), None) => eprintln!("No earlier version was supplied."),
        (Ok(store), Some(prev)) => match check_previous(store, prev, &def, now) {
            Err(e) => eprintln!(
                "WARNING: no diff, the earlier version in the request was refused: {}",
                shown(&format!("{e:#}"))
            ),
            Ok((prev, id)) => {
                eprintln!(
                    "Compared with version {} (content id {id}). The server chose that version: \
                     rely on the full action above.\n",
                    prev.version
                );
                let label = format!("version {}", prev.version);
                eprintln!("{}", unified_diff(&render(&prev)?, &full, &label));
            }
        },
    }
    let id = hex::encode(content_id(&payload));
    eprintln!("Content id: {id}");
    confirm()?;

    let signer = open_backend(&a.backend, a.expect_key_id.as_deref(), true)?;
    let env = sign_envelope(TYPE_DEFINITION, payload, &[signer.as_ref()])
        .map_err(|e| anyhow!("signing failed: {e}"))?;
    if let Ok(store) = &store
        && let Err(e) = store.verify_role(&env, Role::Catalog, now)
    {
        bail!("this signature would not be accepted for the catalog: {e}");
    }
    let bytes = env
        .to_bytes()
        .map_err(|e| anyhow!("cannot encode envelope: {e}"))?;
    write_out(&a.out, &bytes, a.force)?;
    println!("wrote {}", a.out.display());
    println!("content_id: {id}");
    println!("signer: {}", hex::encode(signer.key_id().0));
    Ok(())
}

/// Ways to run text as code. Matched without regard to case; it cannot catch
/// every spelling, so a clean result proves nothing.
const EXECUTES_TEXT: &[&str] = &[
    "invoke-expression",
    "iex",
    "-command",
    "-encodedcommand",
    "[scriptblock]::create",
    "add-type",
];

/// Whether `word` occurs in `text` and is not part of a longer word.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    text.match_indices(word).any(|(i, _)| {
        !part(text[..i].chars().next_back()) && !part(text[i + word.len()..].chars().next())
    })
}

/// What the signer should look for in the scripts of `def`: the parameters
/// they read, which whoever runs the action controls, and code that may
/// execute text.
fn script_notes(def: &Definition) -> Vec<String> {
    let scripts: Vec<String> = def
        .all_steps()
        .filter(|(_, s)| s.block == SCRIPT_BLOCK)
        .filter_map(|(_, s)| match s.args.get("script") {
            Some(Arg::Lit(v)) => v.as_text().map(str::to_ascii_lowercase),
            _ => None,
        })
        .collect();
    if scripts.is_empty() {
        return vec![];
    }
    let mut out = vec!["WARNING: this action runs scripts as SYSTEM.".to_owned()];
    let used: Vec<String> = def
        .params
        .iter()
        .map(|p| format!("RMM_PARAM_{}", p.name.to_ascii_uppercase()))
        .filter(|v| scripts.iter().any(|s| has_word(s, &v.to_ascii_lowercase())))
        .collect();
    if !used.is_empty() {
        out.push(format!(
            "The scripts read values chosen by whoever runs the action: {}. \
             Do not sign if a script executes one of them.",
            used.join(", ")
        ));
    }
    let risky: Vec<&str> = EXECUTES_TEXT
        .iter()
        .copied()
        .filter(|w| scripts.iter().any(|s| has_word(s, w)))
        .collect();
    if !risky.is_empty() {
        out.push(format!(
            "WARNING: the scripts may execute text as code: {}. Check where that text comes from.",
            risky.join(", ")
        ));
    }
    out
}

/// The id the server and agents use for this payload.
fn content_id(payload: &[u8]) -> [u8; 32] {
    Envelope {
        v: rmm_trust::envelope::ENVELOPE_VERSION,
        r#type: TYPE_DEFINITION.to_owned(),
        payload: rmm_trust::keys::Bytes(payload.to_vec()),
        sigs: vec![],
    }
    .content_id()
}

/// `s` with everything but printable ASCII and tabs replaced by `«U+XXXX»`.
/// The marker is itself not ASCII, so the text cannot fake one.
fn shown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\t' || c == ' ' || c.is_ascii_graphic() {
            out.push(c);
        } else {
            out.push_str(&format!("«U+{:04X}»", u32::from(c)));
        }
    }
    out
}

/// Order of the top-level fields; any other field is shown after these.
const FIELDS: &[&str] = &[
    "id",
    "version",
    "title",
    "description",
    "capability",
    "reversible",
    "max_autonomy",
    "min_agent_version",
    "platforms",
    "timeout_s",
    "params",
    "precheck",
    "steps",
    "verify",
    "rollback",
];

/// Every field of `def` as text, one value per line. Generic over the JSON
/// form, so a field added to definitions later cannot be left out.
fn render(def: &Definition) -> Result<String> {
    let Value::Object(mut map) = serde_json::to_value(def)? else {
        bail!("definition is not an object");
    };
    let mut out = String::new();
    for f in FIELDS {
        if let Some(v) = map.remove(*f) {
            field(&mut out, 0, f, &v);
        }
    }
    for (k, v) in &map {
        field(&mut out, 0, k, v);
    }
    Ok(out)
}

fn field(out: &mut String, depth: usize, key: &str, v: &Value) {
    let pad = "  ".repeat(depth);
    out.push_str(&format!("{pad}{}:", shown(key)));
    match v {
        Value::Object(m) if !m.is_empty() => {
            out.push('\n');
            for (k, v) in m {
                field(out, depth + 1, k, v);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            out.push('\n');
            for (i, v) in a.iter().enumerate() {
                field(out, depth + 1, &format!("#{}", i + 1), v);
            }
        }
        // Multi-line text (scripts): numbered lines, so none can pass for a field.
        Value::String(s) if s.contains('\n') => {
            let n = s.split('\n').count();
            out.push_str(&format!(" text, {n} lines\n"));
            for (i, line) in s.split('\n').enumerate() {
                out.push_str(&format!("{pad}  {:>4} | {}\n", i + 1, shown(line)));
            }
        }
        Value::String(s) => out.push_str(&format!(" \"{}\"\n", shown(s))),
        other => out.push_str(&format!(" {other}\n")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SPOOLER: &str = include_str!("../../../catalog/printing.spooler-restart.json");

    #[test]
    fn hidden_characters_are_visible() {
        assert_eq!(shown("a\u{202e}b\u{1b}[2J"), "a«U+202E»b«U+001B»[2J");
        assert_eq!(shown("«U+0041»"), "«U+00AB»U+0041«U+00BB»");
        assert_eq!(shown("dir C:\\x\t'y'"), "dir C:\\x\t'y'");
    }

    #[test]
    fn scripts_are_numbered_lines() {
        let mut out = String::new();
        let v = Value::String("one\r\nsteps: \"x\"\u{2028}y".into());
        field(&mut out, 0, "script", &v);
        assert_eq!(
            out,
            "script: text, 2 lines\n     1 | one«U+000D»\n     2 | steps: \"x\"«U+2028»y\n"
        );
    }

    #[test]
    fn script_notes_name_parameters_and_risky_calls() {
        let mut def: Definition = serde_json::from_str(SPOOLER).unwrap();
        assert!(script_notes(&def).is_empty());
        let mut with = |script: &str| {
            def.params = serde_json::from_value(serde_json::json!([
                {"name": "path", "kind": "string", "required": true},
                {"name": "path_b", "kind": "string", "required": true},
            ]))
            .unwrap();
            def.steps = serde_json::from_value(serde_json::json!([
                {"block": "script.run", "args": {"script": {"lit": script}}}
            ]))
            .unwrap();
            script_notes(&def).join("\n")
        };
        let plain = with("Get-Item $env:rmm_param_PATH_B; Complex-Thing");
        assert!(plain.contains("RMM_PARAM_PATH_B.") && !plain.contains("RMM_PARAM_PATH,"));
        assert!(!plain.contains("execute text"), "{plain}");
        let risky = with("IEX $env:RMM_PARAM_PATH");
        assert!(
            risky.contains("RMM_PARAM_PATH.") && risky.contains("as code: iex"),
            "{risky}"
        );
    }

    #[test]
    fn every_field_is_rendered() {
        let mut def: Definition = serde_json::from_str(SPOOLER).unwrap();
        def.description = "Stops it.\nid: \"other\"".into();
        let text = render(&def).unwrap();
        let Value::Object(map) = serde_json::to_value(&def).unwrap() else {
            panic!("not an object");
        };
        for k in map.keys() {
            assert!(text.lines().any(|l| l.starts_with(&format!("{k}:"))), "{k}");
        }
        for want in [
            "service.stop",
            "files.quarantine",
            "retries: 2",
            "\"spool\"",
            "description: text, 2 lines\n     1 | Stops it.\n     2 | id: \"other\"\n",
        ] {
            assert!(text.contains(want), "missing {want} in {text}");
        }
    }
}
