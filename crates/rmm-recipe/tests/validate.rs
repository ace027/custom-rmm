use std::collections::BTreeMap;

use ciborium::Value;
use rmm_proto::canonical::{from_canonical_slice, to_canonical_vec};
use rmm_recipe::RecipeError;
use rmm_recipe::definition::{Arg, Definition, OnFail, ParamKind, ParamSpec, Platform, Step};
use rmm_recipe::result::{ActionResult, Outcome, RejectReason, StageOutcome};
use rmm_recipe::validate::{BLOCKS, MAX_DESCRIPTION, validate_definition, validate_params};

const SPOOLER: &str = include_str!("../../../catalog/printing.spooler-restart.json");

fn spooler() -> Definition {
    serde_json::from_str(SPOOLER).expect("spooler draft parses")
}

fn lit(s: &str) -> Arg {
    Arg::Lit(Value::Text(s.into()))
}

fn step(block: &str, args: &[(&str, Arg)]) -> Step {
    Step {
        block: block.into(),
        args: args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
        retries: 0,
        on_fail: OnFail::Abort,
    }
}

fn query(name: &str) -> Step {
    step("service.query", &[("name", lit(name))])
}

fn param(name: &str, kind: ParamKind) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        kind,
        required: true,
        enum_values: vec![],
        max_len: None,
        min: None,
        max: None,
    }
}

fn simple() -> Definition {
    let mut d = spooler();
    d.precheck.clear();
    d.verify.clear();
    d.rollback.clear();
    d.steps = vec![query("Spooler")];
    d
}

#[test]
fn spooler_draft_validates_and_round_trips() {
    let d = spooler();
    validate_definition(&d, BLOCKS).expect("valid");
    let bytes = d.to_canonical().expect("encode");
    assert_eq!(
        Definition::from_envelope_payload(&bytes).expect("decode"),
        d
    );
}

/// Every definition in `catalog/` can be signed as it is.
#[test]
fn the_whole_catalog_validates() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../catalog");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).expect("catalog") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read");
        let d: Definition = serde_json::from_str(&text).expect("parses");
        validate_definition(&d, BLOCKS).unwrap_or_else(|e| panic!("{}: {e}", d.id));
        assert_eq!(path.file_stem().and_then(|s| s.to_str()), Some(&*d.id));
        seen += 1;
    }
    assert!(seen >= 3, "only {seen} definitions found");
}

/// Definitions signed before a field existed must keep their bytes.
#[test]
fn an_absent_description_stays_out_of_the_encoding() {
    let bytes = spooler().to_canonical().expect("encode");
    let mut doc: Value = from_canonical_slice(&bytes).expect("map");
    let fields = doc.as_map_mut().expect("map");
    let key = Value::Text("description".into());
    assert!(fields.iter().all(|(k, _)| *k != key));

    // An explicit empty text is a second encoding of the same thing: refused.
    fields.push((key, Value::Text(String::new())));
    let explicit = to_canonical_vec(&doc).expect("encode");
    assert!(Definition::from_envelope_payload(&explicit).is_err());
}

#[test]
fn descriptions_are_short_plain_text() {
    let mut d = simple();
    d.description = "Stops the spooler.\nWaiting jobs are lost.".into();
    assert!(validate_definition(&d, BLOCKS).is_err(), "0.1.0 is too old");
    d.min_agent_version = "0.2.0".into();
    validate_definition(&d, BLOCKS).expect("valid");
    let bytes = d.to_canonical().expect("encode");
    assert_eq!(
        Definition::from_envelope_payload(&bytes).expect("decode"),
        d
    );
    for (text, ok) in [
        ("é".repeat(MAX_DESCRIPTION / 2), true),
        ("x".repeat(MAX_DESCRIPTION + 1), false),
        (" \n".into(), false),
        ("a\tb".into(), false),
        ("a\0b".into(), false),
        ("a\u{1b}[2Jb".into(), false),
    ] {
        d.description = text;
        assert_eq!(
            validate_definition(&d, BLOCKS).is_ok(),
            ok,
            "{:?}",
            d.description
        );
    }
}

#[test]
fn text_direction_cannot_be_changed() {
    for c in ('\u{202a}'..='\u{202e}').chain('\u{2066}'..='\u{2069}') {
        let mut d = simple();
        d.title = format!("Keeps {c}files");
        validate_definition(&d, BLOCKS).expect("an action signed before the rule");
        d.min_agent_version = "0.2.0".into();
        assert!(validate_definition(&d, BLOCKS).is_err(), "title {c:?}");
        d.title = "Keeps files".into();
        validate_definition(&d, BLOCKS).expect("valid");
        d.description = format!("Keeps {c}files");
        assert!(
            validate_definition(&d, BLOCKS).is_err(),
            "description {c:?}"
        );
    }
}

#[test]
fn cleaning_needs_a_new_enough_agent() {
    let text = include_str!("../../../catalog/maintenance.disk-cleanup.json");
    let mut d: Definition = serde_json::from_str(text).expect("parses");
    d.min_agent_version = "0.2.9".into();
    assert!(validate_definition(&d, BLOCKS).is_err());
}

/// Definitions signed before `platforms` existed must keep their bytes.
#[test]
fn absent_platforms_stay_out_of_the_encoding() {
    let d = spooler();
    let bytes = d.to_canonical().expect("encode");
    let mut doc: Value = from_canonical_slice(&bytes).expect("map");
    let fields = doc.as_map_mut().expect("map");
    let key = Value::Text("platforms".into());
    assert!(fields.iter().all(|(k, _)| *k != key));
    assert!(["windows", "linux", "macos"].iter().all(|os| d.runs_on(os)));

    // An explicit empty list is a second encoding of the same thing: refused.
    fields.push((key, Value::Array(vec![])));
    let explicit = to_canonical_vec(&doc).expect("encode");
    assert!(Definition::from_envelope_payload(&explicit).is_err());
}

#[test]
fn platforms_need_a_new_enough_agent() {
    let mut d = simple();
    d.platforms = vec![Platform::Windows, Platform::Linux];
    assert!(validate_definition(&d, BLOCKS).is_err(), "0.1.0 is too old");
    for (v, ok) in [("0.2.0-rc.1", false), ("0.2.0", true), ("1.4.0", true)] {
        d.min_agent_version = v.into();
        assert_eq!(validate_definition(&d, BLOCKS).is_ok(), ok, "{v}");
    }
    assert!(d.runs_on("windows") && d.runs_on("linux") && !d.runs_on("macos"));
    let bytes = d.to_canonical().expect("encode");
    assert_eq!(
        Definition::from_envelope_payload(&bytes).expect("decode"),
        d
    );
    for p in Platform::ALL {
        assert_eq!(serde_json::to_value(p).expect("json"), p.as_str());
    }
    d.platforms.push(Platform::Linux);
    assert!(validate_definition(&d, BLOCKS).is_err(), "duplicate");
}

fn script(text: &str) -> Step {
    step(
        "script.run",
        &[
            ("script", lit(text)),
            ("timeout_s", Arg::Lit(Value::Integer(60.into()))),
        ],
    )
}

const STOP: &str = "$ErrorActionPreference = 'Stop'";

fn scripted() -> Definition {
    let mut d = simple();
    d.capability = "script".into();
    d.platforms = vec![Platform::Windows];
    d.min_agent_version = "0.3.0".into();
    d.max_autonomy = 1;
    d.steps = vec![script(&format!("{STOP}\r\nGet-Date"))];
    d
}

#[test]
fn scripts_validate_and_may_use_other_blocks() {
    let mut d = scripted();
    d.precheck = vec![query("Spooler")];
    d.rollback = vec![step("files.restore", &[]), script(STOP)];
    validate_definition(&d, BLOCKS).expect("valid");
}

#[test]
fn script_text_is_only_ever_a_literal() {
    let mut d = scripted();
    d.precheck = vec![query("Spooler")];
    d.params = vec![param("code", ParamKind::String)];
    for arg in [
        Arg::Param("code".into()),
        Arg::Snapshot("service.query".into()),
        Arg::Lit(Value::Bool(true)),
    ] {
        d.steps[0].args.insert("script".into(), arg);
        assert!(matches!(
            validate_definition(&d, BLOCKS),
            Err(RecipeError::InvalidArg(_))
        ));
    }
}

#[test]
fn script_text_rules() {
    for bad in [
        "",
        "Get-Date",
        "\n$ErrorActionPreference = 'Stop'",
        "$ErrorActionPreference = 'Stop'; Get-Date",
        "$ErrorActionPreference = 'Stop'\rGet-Date",
        "$ErrorActionPreference = 'Stop'\n\0",
    ] {
        let mut d = scripted();
        d.steps = vec![script(bad)];
        assert!(validate_definition(&d, BLOCKS).is_err(), "{bad:?}");
    }
    // The size limit covers all scripts together.
    let half = format!("{STOP}\n{}", "x".repeat(32 * 1024 - STOP.len() - 1));
    let mut d = scripted();
    d.steps = vec![script(&half), script(&half)];
    validate_definition(&d, BLOCKS).expect("exactly 64 KiB");
    d.rollback = vec![script(STOP)];
    assert!(validate_definition(&d, BLOCKS).is_err());
}

#[test]
fn scripts_need_their_capability_platform_autonomy_and_agent() {
    let edits: [fn(&mut Definition); 6] = [
        |d| d.capability = "service".into(),
        |d| d.capability = "files.write".into(),
        |d| d.platforms.push(Platform::Linux),
        |d| d.platforms.clear(),
        |d| d.max_autonomy = 2,
        |d| d.min_agent_version = "0.2.0".into(),
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        let mut d = scripted();
        edit(&mut d);
        assert!(validate_definition(&d, BLOCKS).is_err(), "edit {i}");
    }
}

#[test]
fn text_parameters_may_not_contain_a_nul() {
    let mut e = param("mode", ParamKind::Enum);
    e.enum_values = vec!["a\0b".into()];
    let d = with_params(vec![param("s", ParamKind::String), e]);
    let values = |s: &str, mode: &str| {
        BTreeMap::from([
            ("s".to_owned(), Value::Text(s.into())),
            ("mode".to_owned(), Value::Text(mode.into())),
        ])
    };
    for v in [values("x\0Path=C:\\evil", "a"), values("x", "a\0b")] {
        assert!(matches!(
            validate_params(&d, &v),
            Err(RecipeError::InvalidParam(m)) if m.contains("NUL")
        ));
    }
}

#[test]
fn unknown_block() {
    let mut d = simple();
    d.steps.push(step("shell.exec", &[]));
    assert_eq!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::UnknownBlock("shell.exec".into()))
    );
}

#[test]
fn param_not_declared() {
    let mut d = simple();
    d.steps = vec![step("service.query", &[("name", Arg::Param("svc".into()))])];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
}

#[test]
fn param_wrong_kind_for_arg() {
    let mut d = simple();
    d.params = vec![param("svc", ParamKind::Int)];
    d.steps = vec![step("service.query", &[("name", Arg::Param("svc".into()))])];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
    d.params = vec![param("svc", ParamKind::String)];
    validate_definition(&d, BLOCKS).expect("string param fits a text arg");
}

#[test]
fn literal_wrong_type_missing_and_unknown_args() {
    let mut d = simple();
    d.steps = vec![step(
        "service.query",
        &[("name", Arg::Lit(Value::Integer(1.into())))],
    )];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
    d.steps = vec![step("service.query", &[])];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
    d.steps = vec![step(
        "service.query",
        &[("name", lit("a")), ("extra", lit("b"))],
    )];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
}

#[test]
fn snapshot_before_producer_is_rejected() {
    let mut d = simple();
    d.steps = vec![step(
        "service.wait",
        &[
            ("name", lit("Spooler")),
            ("state", Arg::Snapshot("service.query".into())),
            ("timeout_s", Arg::Lit(Value::Integer(5.into()))),
        ],
    )];
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidArg(_))
    ));
    d.precheck = vec![query("Spooler")];
    validate_definition(&d, BLOCKS).expect("snapshot after producer");
}

#[test]
fn too_many_steps() {
    let mut d = simple();
    d.steps = (0..33).map(|_| query("Spooler")).collect();
    assert_eq!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::TooManySteps)
    );
    d.steps.pop();
    d.steps.pop();
    validate_definition(&d, BLOCKS).expect("31 steps fit");
    d.steps.push(query("Spooler"));
    validate_definition(&d, BLOCKS).expect("32 steps fit");
}

#[test]
fn retries_bound() {
    let mut d = simple();
    d.steps[0].retries = 3;
    validate_definition(&d, BLOCKS).expect("3 retries fit");
    d.steps[0].retries = 4;
    assert_eq!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidRetries)
    );
}

#[test]
fn capability_group_must_be_allowed() {
    let mut d = simple();
    d.capability = "files.write".into();
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::CapabilityMismatch(_))
    ));
}

#[test]
fn definition_field_bounds() {
    let mut d = simple();
    d.timeout_s = 901;
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidDefinition(_))
    ));
    let mut d = simple();
    d.min_agent_version = "latest".into();
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidDefinition(_))
    ));
    let mut d = simple();
    d.id = "Bad Name".into();
    assert!(matches!(
        validate_definition(&d, BLOCKS),
        Err(RecipeError::InvalidDefinition(_))
    ));
}

#[test]
fn unknown_field_is_a_decode_error() {
    let mut v: serde_json::Value = serde_json::from_str(SPOOLER).expect("json");
    v["surprise"] = serde_json::json!(1);
    assert!(serde_json::from_value::<Definition>(v).is_err());

    // and in canonical CBOR
    let d = spooler();
    let Value::Map(mut m) = Value::serialized(&d).expect("value") else {
        panic!("definition is a map");
    };
    m.push((Value::Text("surprise".into()), Value::Integer(1.into())));
    let bytes = rmm_proto::canonical::encode_value(&Value::Map(m)).expect("encode");
    assert!(matches!(
        Definition::from_envelope_payload(&bytes),
        Err(RecipeError::Decode(_))
    ));
}

#[test]
fn non_canonical_payload_is_rejected() {
    let mut bytes = spooler().to_canonical().expect("encode");
    bytes.push(0);
    assert!(matches!(
        Definition::from_envelope_payload(&bytes),
        Err(RecipeError::Decode(_))
    ));
}

fn params(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect()
}

fn with_params(specs: Vec<ParamSpec>) -> Definition {
    let mut d = simple();
    d.params = specs;
    d
}

#[test]
fn string_params() {
    let mut p = param("label", ParamKind::String);
    p.max_len = Some(4);
    let d = with_params(vec![p]);
    validate_params(&d, &params(&[("label", Value::Text("abcd".into()))])).expect("fits");
    for bad in [Value::Text("abcde".into()), Value::Integer(1.into())] {
        assert!(matches!(
            validate_params(&d, &params(&[("label", bad)])),
            Err(RecipeError::InvalidParam(_))
        ));
    }
}

#[test]
fn enum_params() {
    let mut p = param("mode", ParamKind::Enum);
    p.enum_values = vec!["fast".into(), "safe".into()];
    let d = with_params(vec![p]);
    validate_definition(&d, BLOCKS).expect("valid");
    validate_params(&d, &params(&[("mode", Value::Text("safe".into()))])).expect("member");
    assert!(matches!(
        validate_params(&d, &params(&[("mode", Value::Text("other".into()))])),
        Err(RecipeError::InvalidParam(_))
    ));
}

#[test]
fn int_params() {
    let mut p = param("n", ParamKind::Int);
    p.min = Some(1);
    p.max = Some(10);
    let d = with_params(vec![p]);
    for ok in [1, 10] {
        validate_params(&d, &params(&[("n", Value::Integer(ok.into()))])).expect("in range");
    }
    for bad in [0, 11, -5] {
        assert!(matches!(
            validate_params(&d, &params(&[("n", Value::Integer(bad.into()))])),
            Err(RecipeError::InvalidParam(_))
        ));
    }
    assert!(matches!(
        validate_params(&d, &params(&[("n", Value::Text("3".into()))])),
        Err(RecipeError::InvalidParam(_))
    ));
}

#[test]
fn bool_params_missing_and_undeclared() {
    let mut opt = param("force", ParamKind::Bool);
    opt.required = false;
    let d = with_params(vec![opt, param("must", ParamKind::Bool)]);
    validate_params(&d, &params(&[("must", Value::Bool(true))])).expect("optional may be absent");
    assert!(matches!(
        validate_params(&d, &params(&[])),
        Err(RecipeError::InvalidParam(_))
    ));
    assert!(matches!(
        validate_params(
            &d,
            &params(&[("must", Value::Bool(true)), ("zzz", Value::Bool(true))])
        ),
        Err(RecipeError::InvalidParam(_))
    ));
    assert!(matches!(
        validate_params(&d, &params(&[("must", Value::Text("yes".into()))])),
        Err(RecipeError::InvalidParam(_))
    ));
}

#[test]
fn result_round_trip_and_rules() {
    let r = ActionResult {
        cmd_id: rmm_trust::keys::Bytes(vec![7; 16]),
        agent_id: "agent_x".into(),
        definition_content_id: rmm_trust::keys::KeyId([1; 32]),
        outcome: Outcome::Rejected,
        reason: Some(RejectReason::Expired),
        stages: vec![StageOutcome {
            stage: rmm_recipe::definition::Stage::Precheck,
            ok: false,
            started_at: 1,
            finished_at: 2,
            detail: "x".into(),
        }],
        finished_at: 3,
    };
    r.validate().expect("valid");
    let bytes = r.to_canonical().expect("encode");
    assert_eq!(
        ActionResult::from_envelope_payload(&bytes).expect("decode"),
        r
    );
    let mut bad = r.clone();
    bad.reason = None;
    assert!(bad.validate().is_err());
    let mut bad = r;
    bad.stages[0].detail = "x".repeat(4097);
    assert!(bad.validate().is_err());
}
