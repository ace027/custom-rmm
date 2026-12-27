//! `xtask catalog [--check]`: puts the scripts of `catalog/scripts` into the
//! definitions of `catalog`. A script file is named
//! `<definition id>.<stage>.ps1`, so a stage holds at most one script.

use std::collections::BTreeSet;
use std::path::Path;

use rmm_recipe::definition::{Arg, Definition, Stage, Step};
use rmm_recipe::validate::{BLOCKS, SCRIPT_BLOCK, validate_definition};

fn files(dir: &Path, extension: &str) -> Result<BTreeSet<String>, String> {
    let list = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(list
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(extension))
        .collect())
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Write the scripts into the definitions, or with `check` only compare.
pub fn run(root: &Path, check: bool) -> Result<(), String> {
    let dir = root.join("catalog");
    let mut unused = files(&dir.join("scripts"), ".ps1")?;
    for name in files(&dir, ".json")? {
        let path = dir.join(&name);
        let current = read(&path)?;
        let mut def: Definition =
            serde_json::from_str(&current).map_err(|e| format!("{name}: {e}"))?;
        let id = def.id.clone();
        let mut fill = |stage: Stage, label: &str, steps: &mut [Step]| -> Result<bool, String> {
            let mut scripts = steps.iter_mut().filter(|s| s.block == SCRIPT_BLOCK);
            let Some(step) = scripts.next() else {
                return Ok(false);
            };
            if scripts.next().is_some() {
                return Err(format!("{name}: two scripts in stage {stage:?}"));
            }
            let file = format!("{id}.{label}.ps1");
            let text = read(&dir.join("scripts").join(&file))?;
            unused.remove(&file);
            step.args
                .insert("script".into(), Arg::Lit(ciborium::Value::Text(text)));
            Ok(true)
        };
        let filled = [
            fill(Stage::Precheck, "precheck", &mut def.precheck)?,
            fill(Stage::Steps, "steps", &mut def.steps)?,
            fill(Stage::Verify, "verify", &mut def.verify)?,
            fill(Stage::Rollback, "rollback", &mut def.rollback)?,
        ];
        if !filled.contains(&true) {
            continue;
        }
        validate_definition(&def, BLOCKS).map_err(|e| format!("{name}: {e}"))?;
        let mut text = serde_json::to_string_pretty(&def).map_err(|e| e.to_string())?;
        text.push('\n');
        if text == current {
            continue;
        }
        if check {
            return Err(format!(
                "catalog/{name} is stale; run cargo run -p xtask -- catalog"
            ));
        }
        std::fs::write(&path, text).map_err(|e| format!("write {name}: {e}"))?;
    }
    match unused.first() {
        Some(f) => Err(format!("catalog/scripts/{f} belongs to no definition")),
        None => Ok(()),
    }
}
