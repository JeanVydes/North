//! Host-owned model catalog and supervised inference services.

mod activation;
mod catalog;
mod host;
mod mapping;
mod service;

pub(crate) use activation::Activation;
pub(crate) use host::{InferenceServices, reserved_declarations};
