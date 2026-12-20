//! Host-owned model catalog and supervised inference services.

mod activation;
pub(super) mod bounds;
mod catalog;
mod host;
mod mapping;
mod provenance;
mod service;

pub(crate) use activation::Activation;
pub(crate) use host::{InferenceServices, reserved_declarations};
