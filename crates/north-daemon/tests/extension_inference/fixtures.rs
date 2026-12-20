//! Fixture extension sources and manifests for the inference services test.

pub(super) const CONTRACTS_MANIFEST: &str = r#"[package]
name = "example-fixture-contracts"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
north-extension-api = { workspace = true }
"#;

pub(super) const CONTRACTS_SOURCE: &str = include_str!("fixtures/contracts.rs.txt");

pub(super) const PROBE_MANIFEST: &str = r#"[package]
name = "example-inference-probe"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
example-fixture-contracts = { path = "../example-fixture-contracts" }
north-extension-api = { workspace = true }
north-inference-api = { workspace = true }
north-selection = { workspace = true }
norte-core = { workspace = true }
async-trait = { workspace = true }
tokio = { workspace = true }
"#;

pub(super) const PROBE_MANIFEST_TOML: &str = r#"[extension]
id = "example.inference-probe"
name = "Example Inference Probe"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[provides."example.probe.marker"]
version = "0.1.0"

[requires."north.inference.catalog"]
version = "1.0.0"
cardinality = "exactly-one"

[requires."north.inference.execute"]
version = "1.0.0"
cardinality = "exactly-one"
"#;

pub(super) const PROBE_SOURCE: &str = include_str!("fixtures/probe.rs.txt");

pub(super) const SECOND_MANIFEST: &str = r#"[package]
name = "example-inference-second"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
north-extension-api = { workspace = true }
north-inference-api = { workspace = true }
north-selection = { workspace = true }
norte-core = { workspace = true }
async-trait = { workspace = true }
tokio = { workspace = true }
"#;

pub(super) const SECOND_MANIFEST_TOML: &str = r#"[extension]
id = "example.inference-second"
name = "Example Inference Second"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[requires."north.inference.catalog"]
version = "1.0.0"
cardinality = "exactly-one"

[requires."north.inference.execute"]
version = "1.0.0"
cardinality = "exactly-one"
"#;

pub(super) const SECOND_SOURCE: &str = include_str!("fixtures/second.rs.txt");

pub(super) fn multi_manifest(name: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
example-fixture-contracts = {{ path = "../example-fixture-contracts" }}
north-extension-api = {{ workspace = true }}
async-trait = {{ workspace = true }}
"#
    )
}

pub(super) fn multi_manifest_toml(id: &str) -> String {
    format!(
        r#"[extension]
id = "{id}"
name = "Multi Contributor"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[provides."example.multi"]
version = "0.1.0"
"#
    )
}

pub(super) const MULTI_A_SOURCE: &str = include_str!("fixtures/multi_a.rs.txt");
pub(super) const MULTI_B_SOURCE: &str = include_str!("fixtures/multi_b.rs.txt");

pub(super) const READER_MANIFEST: &str = r#"[package]
name = "example-multi-reader"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
example-fixture-contracts = { path = "../example-fixture-contracts" }
north-extension-api = { workspace = true }
async-trait = { workspace = true }
"#;

pub(super) const READER_MANIFEST_TOML: &str = r#"[extension]
id = "example.multi-reader"
name = "Multi Reader"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[requires."example.multi"]
version = "0.1.0"
cardinality = "one-or-more"
"#;

pub(super) const READER_SOURCE: &str = include_str!("fixtures/multi_reader.rs.txt");

pub(super) const RESERVED_MANIFEST: &str = r#"[package]
name = "example-reserved"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
north-extension-api = { workspace = true }
async-trait = { workspace = true }
"#;

pub(super) const RESERVED_MANIFEST_TOML: &str = r#"[extension]
id = "example.reserved"
name = "Reserved Publisher"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[provides."north.inference.catalog"]
version = "1.0.0"
"#;

pub(super) const RESERVED_SOURCE: &str = include_str!("fixtures/reserved.rs.txt");

pub(super) const BOOM_MANIFEST: &str = r#"[package]
name = "example-boom"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
example-fixture-contracts = { path = "../example-fixture-contracts" }
north-extension-api = { workspace = true }
async-trait = { workspace = true }
"#;

pub(super) const BOOM_MANIFEST_TOML: &str = r#"[extension]
id = "example.boom"
name = "Boom"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[requires."example.probe.marker"]
version = "0.1.0"
cardinality = "exactly-one"
"#;

pub(super) const BOOM_SOURCE: &str = include_str!("fixtures/boom.rs.txt");

pub(super) const CATALOG_MANIFEST: &str = r#"[package]
name = "example-catalog-empty"
version = "0.1.0"
edition = "2024"
rust-version = "1.94"
publish = false

[dependencies]
north-extension-api = { workspace = true }
north-inference-api = { workspace = true }
north-selection = { workspace = true }
async-trait = { workspace = true }
"#;

pub(super) const CATALOG_MANIFEST_TOML: &str = r#"[extension]
id = "example.catalog-empty"
name = "Example Catalog Empty"
version = "0.1.0"
license = "MIT"

[compatibility]
extension_api = "0.1.0"

[requires."north.inference.catalog"]
version = "1.0.0"
cardinality = "exactly-one"

[requires."north.inference.execute"]
version = "1.0.0"
cardinality = "exactly-one"
"#;

pub(super) const CATALOG_SOURCE: &str = include_str!("fixtures/catalog_empty.rs.txt");
