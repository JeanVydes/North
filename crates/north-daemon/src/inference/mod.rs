//! Host-owned model catalog and supervised inference services.

mod activation;
pub(super) mod bounds;
mod catalog;
mod host;
mod mapping;
pub(crate) mod provenance;
mod service;
mod signing_key;

pub(crate) use activation::Activation;
pub(crate) use host::{InferenceLifetime, InferenceServices, reserved_declarations};
