//! Stage A acceptance suite for the native extension host (EH-01..EH-30).
//!
//! Cases run the real host registry, real Git sources, the generated Cargo
//! composition, the real daemon process and real process signals. Fixture
//! provider contact is a synthetic local service; no live provider is called.

#[path = "eh/config_cases.rs"]
mod config_cases;
#[path = "eh/end_to_end.rs"]
mod end_to_end;
#[path = "eh/graph_cases.rs"]
mod graph_cases;
#[path = "eh/identity_cases.rs"]
mod identity_cases;
#[path = "eh/lock_cases.rs"]
mod lock_cases;
#[path = "eh/process.rs"]
mod process;
#[path = "eh/process_cases.rs"]
mod process_cases;
#[path = "eh/profile_cases.rs"]
mod profile_cases;
#[path = "eh/publication_cases.rs"]
mod publication_cases;
#[path = "eh/registry_cases.rs"]
mod registry_cases;
#[path = "eh/registry_extras.rs"]
mod registry_extras;
#[path = "eh/registry_lifecycle.rs"]
mod registry_lifecycle;
#[path = "eh/registry_types.rs"]
mod registry_types;
#[path = "eh/report_cases.rs"]
mod report_cases;
#[path = "eh/source_cases.rs"]
mod source_cases;
#[path = "eh/support.rs"]
mod support;
