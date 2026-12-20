//! Generated composed-host entrypoint rendering.

use crate::build::GeneratedExtension;
use std::fmt::Write as _;

fn literal(value: &str) -> String {
    format!("{value:?}")
}

pub(crate) fn render_main(extensions: &[GeneratedExtension], composition: &str) -> String {
    let mut out = String::new();
    out.push_str("use std::process::ExitCode;\n");
    out.push_str("fn main() -> ExitCode {\n");
    out.push_str("    match build() {\n");
    out.push_str("        Ok(composition) => north_daemon::start_composed(composition),\n");
    out.push_str("        Err(error) => { eprintln!(\"northd: composed host: {error}\"); ExitCode::FAILURE }\n");
    out.push_str("    }\n}\n");
    out.push_str(
        "fn build() -> Result<north_daemon::CompiledComposition, Box<dyn std::error::Error>> {\n",
    );
    out.push_str("    let mut extensions = Vec::new();\n");
    for (index, extension) in extensions.iter().enumerate() {
        let manifest = &extension.manifest;
        let identity = manifest.identity();
        let provides: Vec<String> = manifest
            .provides()
            .iter()
            .map(|(id, provided)| {
                format!(
                    "({}, {})",
                    literal(id.as_str()),
                    literal(&provided.version().to_string())
                )
            })
            .collect();
        let requires: Vec<String> = manifest
            .requires()
            .iter()
            .map(|(id, required)| {
                format!(
                    "({}, {}, north_daemon::Cardinality::{})",
                    literal(id.as_str()),
                    literal(&required.version_requirement().to_string()),
                    cardinality_variant(required.cardinality()),
                )
            })
            .collect();
        out.push_str("    extensions.push(north_daemon::CompiledExtension::new(");
        let _ = writeln!(
            out,
            "{}, {}, {}, {}, {}, {}, {}, &[{}], &[{}], {}, {}, {}, {}, extension_{index:03}::extension)?);",
            literal(identity.id().as_str()),
            literal(identity.name().as_str()),
            literal(&identity.version().to_string()),
            option_literal(
                identity
                    .description()
                    .map(north_extension_api::ExtensionDescription::as_str)
            ),
            option_literal(
                identity
                    .license()
                    .map(north_extension_api::ExtensionLicense::as_str)
            ),
            option_literal(identity.repository()),
            literal(&manifest.compatibility().extension_api().to_string()),
            provides.join(", "),
            requires.join(", "),
            literal(extension.origin.repository().as_str()),
            literal(extension.origin.revision().as_str()),
            literal(extension.origin.package().as_str()),
            literal(extension.manifest_digest.as_str()),
        );
    }
    let _ = writeln!(
        out,
        "    north_daemon::CompiledComposition::new({}, extensions)\n}}",
        literal(composition)
    );
    out
}

fn option_literal(value: Option<&str>) -> String {
    match value {
        Some(text) => format!("Some({})", literal(text)),
        None => "None".to_owned(),
    }
}

fn cardinality_variant(cardinality: north_extension_api::Cardinality) -> &'static str {
    match cardinality {
        north_extension_api::Cardinality::ExactlyOne => "ExactlyOne",
        north_extension_api::Cardinality::ZeroOrOne => "ZeroOrOne",
        north_extension_api::Cardinality::OneOrMore => "OneOrMore",
        north_extension_api::Cardinality::ZeroOrMore => "ZeroOrMore",
    }
}
