//! Deterministic TypeScript contract generator for `north.domain@3`.
//!
//! Run:
//!   cargo run -p north-domain --example `generate_ts_types`
//!   cargo run -p north-domain --example `generate_ts_types` -- --check
use north_domain::{
    AgentWorkspaceScope, Domain, NorthActivity, NorthDomain, NorthMessageEvent, NorthResource,
    NorthResourceKind, NorthSessionTarget,
};
use std::{error::Error, fs, path::PathBuf};

const OUT_PATH: &str = "packages/north-domain/src/generated.ts";
const TEMPLATE: &str = include_str!("generate_ts_types.template.ts");

fn verify_wire_tags() -> Result<(), Box<dyn Error>> {
    assert_eq!(
        serde_json::to_string(&NorthSessionTarget::Service)?,
        r#"{"kind":"service"}"#
    );
    assert_eq!(
        serde_json::to_string(&NorthSessionTarget::AgentWorkspace(
            AgentWorkspaceScope::AllAuthorized
        ))?,
        r#"{"kind":"agent_workspace","value":{"mode":"all_authorized"}}"#
    );
    assert_eq!(
        serde_json::to_string(&NorthSessionTarget::AgentWorkspace(
            AgentWorkspaceScope::AllowList(["build".parse()?].into_iter().collect())
        ))?,
        r#"{"kind":"agent_workspace","value":{"mode":"allow_list","agents":["build"]}}"#
    );
    assert_eq!(
        serde_json::to_string(&NorthResourceKind::Agent)?,
        r#""agent""#
    );
    assert_eq!(
        serde_json::to_string(&NorthResource::Agent("north".parse()?))?,
        r#"{"kind":"agent","resource":"north"}"#
    );
    assert_eq!(
        serde_json::to_string(&NorthActivity::Generating)?,
        r#"{"kind":"generating"}"#
    );
    assert_eq!(
        serde_json::to_string(&NorthMessageEvent::Opened("m1".parse()?))?,
        r#"{"kind":"opened","payload":"m1"}"#
    );
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    verify_wire_tags()?;
    let identity = NorthDomain::identity()?;
    let rendered = TEMPLATE
        .replace("__DOMAIN_NAME__", identity.name.as_str())
        .replace("__DOMAIN_VERSION__", identity.version.as_str());
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(OUT_PATH);
    let check_only = std::env::args().any(|arg| arg == "--check");
    if check_only {
        let existing = fs::read_to_string(&out)?;
        if existing != rendered {
            return Err(format!("generated TS drift detected in {}", out.display()).into());
        }
        println!("PASS: {} matches north-domain", out.display());
    } else {
        fs::write(&out, rendered)?;
        println!("WROTE: {}", out.display());
    }
    Ok(())
}
