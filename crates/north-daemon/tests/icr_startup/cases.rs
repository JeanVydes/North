use super::support::*;
use std::{error::Error, fs, path::Path};

#[test]
fn one_composition_serves_many_providers_models_wires_and_deployments() -> Result<(), Box<dyn Error>>
{
    let (_temp, directory) = private_directory()?;
    let (registry, digest) = locked_dataset()?;
    let settings = directory.join("many.toml");
    fs::write(
        &settings,
        format!(
            r#"
[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "chat"
[daemon.text.descriptor]
id = "north"
name = "North"
description = "Single text inference"
resources = []
[supervisor]
parallelism = 1
recovery_bound = 8
[provider]
registry = {{ path = {registry}, digest = {digest} }}
activation_limit = 8
[provider.deployments.openai-bearer]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:1/v1"
authority = "lane-a"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"
[provider.deployments.openai-header]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:2/v1"
authority = "lane-b"
authentication = {{ scheme = "header", name = "x-api-key" }}
credential_env = "SECOND_API_KEY"
[provider.deployments.subq]
service = "https://api.subq.ai/v1"
proxy = "http://127.0.0.1:3/v1"
authority = "lane-c"
authentication = {{ scheme = "bearer" }}
credential_env = "SUBQ_API_KEY"
[provider.deployments.custom-service]
service = "https://api.private.invalid/v1"
proxy = "http://127.0.0.1:5/v1"
authority = "lane-e"
authentication = {{ scheme = "bearer" }}
credential_env = "PRIVATE_API_KEY"
[provider.bindings.chat]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.chat-via-header]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-header"
[provider.bindings.chat-on-subq]
offering = "subq/savant-1.4"
surface = "subq/chat-completions"
deployment = "subq"
[provider.bindings.second-model]
offering = "openai/gpt-6.2-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.declared]
deployment = "openai-bearer"
[provider.bindings.declared.declared]
provider = "local"
wire = "openai.chat"
model = "private-model"
route = "chat/completions"
capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }}
[provider.bindings.custom-service]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "custom-service"
[provider.bindings.custom-service.declared]
base_url = "https://api.private.invalid/v1"
route = "chat/completions"
capabilities = {{ modalities = {{ input = {{ text = {{}} }}, output = ["text"] }} }}
"#
        ),
    )?;
    let document = fs::read_to_string(&settings)?;
    start_each(
        &document,
        &directory,
        &[
            "chat",
            "chat-via-header",
            "chat-on-subq",
            "second-model",
            "declared",
            "custom-service",
        ],
    )?;
    Ok(())
}

#[test]
fn every_installed_binding_is_selectable_and_authorized() -> Result<(), Box<dyn Error>> {
    let (_temp, directory) = private_directory()?;
    let (registry, digest) = locked_dataset()?;
    let base = format!(
        r#"
[daemon]
listen = "127.0.0.1:0"
principal = "test-owner"
scope = "test"
[daemon.text]
binding = "chat"
[daemon.text.descriptor]
id = "north"
name = "North"
description = "Single text inference"
resources = []
[supervisor]
parallelism = 1
recovery_bound = 8
[provider]
registry = {{ path = {registry}, digest = {digest} }}
activation_limit = 8
[provider.deployments.openai-bearer]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:1/v1"
authority = "lane-a"
authentication = {{ scheme = "bearer" }}
credential_env = "OPENAI_API_KEY"
[provider.bindings.chat]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
"#
    );
    let settings = directory.join("base.toml");
    fs::write(&settings, &base)?;
    let (mut daemon, first) = launch(&settings)?;
    assert!(first.starts_with("northd: ready http://"), "{first}");
    assert!(daemon.0.try_wait()?.is_none());
    // Every installed binding is selectable per execution, so each one is
    // resolved and validated before the composition is admitted.
    let cases = [
        (
            r#"[provider.bindings.unlisted]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "elsewhere"
"#,
            "provider deployment does not match its grant",
        ),
        (
            r#"[provider.bindings.mixed]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.mixed.declared]
provider = "local"
"#,
            "required knowledge is absent",
        ),
        (
            r#"[provider.bindings.foreign-service]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "openai-bearer"
[provider.bindings.foreign-service.declared]
base_url = "https://api.private.invalid/v1"
route = "chat/completions"
capabilities = { modalities = { input = { text = {} }, output = ["text"] } }
"#,
            "provider deployment does not match its grant",
        ),
        (
            r#"[provider.bindings.responses]
offering = "openai/gpt-6.3-astra"
surface = "openai/responses"
deployment = "openai-bearer"
"#,
            "required capability is unsupported",
        ),
        (
            r#"[provider.deployments.absent]
service = "https://api.openai.com/v1"
proxy = "http://127.0.0.1:4/v1"
authority = "lane-d"
authentication = { scheme = "bearer" }
credential_env = "ABSENT_API_KEY"
[provider.bindings.broken]
offering = "openai/gpt-6.3-astra"
surface = "openai/chat-completions"
deployment = "absent"
"#,
            "provider credential unavailable",
        ),
    ];
    for (index, (extra, reason)) in cases.iter().enumerate() {
        let path = directory.join(format!("case-{index}.toml"));
        fs::write(&path, format!("{base}{extra}"))?;
        let (mut rejected, first) = launch(&path)?;
        assert!(first.contains(reason), "{reason}: {first}");
        rejected.wait_failed()?;
    }
    Ok(())
}

/// Each configured alias is a complete composition on its own.
fn start_each(document: &str, directory: &Path, bindings: &[&str]) -> Result<(), Box<dyn Error>> {
    for binding in bindings {
        let (mut daemon, first) = launch(&select(document, directory, binding)?)?;
        assert!(
            first.starts_with("northd: ready http://"),
            "{binding}: {first}"
        );
        assert!(daemon.0.try_wait()?.is_none());
    }
    Ok(())
}
