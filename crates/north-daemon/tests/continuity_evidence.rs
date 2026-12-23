//! Functional checks of the production continuity signing boundary.
#![cfg(target_os = "linux")]

#[path = "private/inference/mod.rs"]
mod inference;

use inference::{Provenance, issue, verify};
use norte_core::{
    Accumulated, ContinuityScope, ContinuityToken, Message, ModelId, ModelRef, ModelRequest, Part,
    ProviderId, TextPart, WireFamily,
};
use north_extension_api::ExtensionId;
use north_inference_api::{ContinuityLimits, ContinuityProof, InferenceError, MessageProof};
use std::sync::{Arc, Barrier};

type R = Result<(), Box<dyn std::error::Error>>;

fn message(payload: Vec<u8>) -> Result<Message, Box<dyn std::error::Error>> {
    let mut part = TextPart::new("native");
    part.continuity = Some(ContinuityToken::new(
        WireFamily::new("test.wire")?,
        ContinuityScope::Any,
        1,
        payload,
    ));
    Ok(Message::new(
        norte_core::Role::Assistant,
        vec![Part::Text(part)],
    ))
}

fn request(message: Message) -> Result<ModelRequest, Box<dyn std::error::Error>> {
    let model = ModelRef::new(ProviderId::new("provider")?, ModelId::new("model")?);
    Ok(ModelRequest::new(model, vec![message]))
}

#[test]
fn evidence_binds_extension_deployment_and_native_tokens_across_reopen() -> R {
    assert_eq!(Provenance::limits(), ContinuityLimits::DEFAULT);
    let root = tempfile::tempdir()?;
    let host = Provenance::open(Some(root.path()))?;
    let extension = ExtensionId::new("example.consumer")?;
    let original = message(b"opaque".to_vec())?;
    let result = Accumulated {
        parts: original.parts.clone(),
        ..Accumulated::default()
    };
    let proof = issue(&host, &extension, &result, &[1; 32])?.ok_or("proof")?;
    let native = request(original)?;
    let association = || MessageProof {
        index: 0,
        proof: proof.clone(),
    };
    assert!(verify(&host, &extension, &native, &[association()], &[1; 32]).is_ok());
    assert!(matches!(
        verify(&host, &extension, &native, &[association()], &[2; 32]),
        Err(InferenceError::IncompatibleContinuity)
    ));
    assert!(matches!(
        verify(
            &host,
            &ExtensionId::new("example.other")?,
            &native,
            &[association()],
            &[1; 32]
        ),
        Err(InferenceError::IncompatibleContinuity)
    ));
    assert!(verify(&host, &extension, &native, &[], &[1; 32]).is_err());
    assert!(
        verify(
            &host,
            &extension,
            &native,
            &[association(), association()],
            &[1; 32]
        )
        .is_err()
    );
    assert!(
        verify(
            &host,
            &extension,
            &request(message(b"changed".to_vec())?)?,
            &[association()],
            &[1; 32]
        )
        .is_err()
    );
    let forged = MessageProof {
        index: 0,
        proof: serde_json::from_slice::<ContinuityProof>(&serde_json::to_vec(&[0_u8; 32])?)?,
    };
    assert!(verify(&host, &extension, &native, &[forged], &[1; 32]).is_err());
    for ordinal in 0_u32..4100 {
        let generated = message(ordinal.to_be_bytes().to_vec())?;
        let result = Accumulated {
            parts: generated.parts,
            ..Accumulated::default()
        };
        assert!(issue(&host, &extension, &result, &[1; 32])?.is_some());
    }
    let reopened = Provenance::open(Some(root.path()))?;
    assert!(verify(&reopened, &extension, &native, &[association()], &[1; 32]).is_ok());
    assert!(!root.path().join("continuity.json").exists());
    // A 60 KiB raw payload fits within the 64 KiB raw limit even after base64+JSON framing.
    let large_valid = message(vec![1; 60 * 1024])?;
    let valid_result = Accumulated {
        parts: large_valid.parts.clone(),
        ..Accumulated::default()
    };
    let large_proof =
        issue(&reopened, &extension, &valid_result, &[1; 32])?.ok_or("large proof")?;
    assert!(
        verify(
            &reopened,
            &extension,
            &request(large_valid)?,
            &[MessageProof {
                index: 0,
                proof: large_proof
            }],
            &[1; 32]
        )
        .is_ok()
    );
    let huge = message(vec![1; 70 * 1024])?;
    let result = Accumulated {
        parts: huge.parts,
        ..Accumulated::default()
    };
    assert!(issue(&reopened, &extension, &result, &[1; 32]).is_err());
    Ok(())
}

#[test]
fn concurrent_initialization_publishes_one_private_key() -> R {
    let root = tempfile::tempdir()?;
    let barrier = Arc::new(Barrier::new(8));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let path = root.path().to_owned();
        let start = Arc::clone(&barrier);
        threads.push(std::thread::spawn(move || {
            start.wait();
            Provenance::open(Some(&path))
        }));
    }
    let extension = ExtensionId::new("example.consumer")?;
    let native = message(b"token".to_vec())?;
    let result = Accumulated {
        parts: native.parts.clone(),
        ..Accumulated::default()
    };
    let mut hosts = Vec::new();
    for thread in threads {
        hosts.push(thread.join().map_err(|_| "initializer failed")??);
    }
    let first = hosts.first().ok_or("host")?;
    let proof = issue(first, &extension, &result, &[3; 32])?.ok_or("proof")?;
    let request = request(native)?;
    for host in hosts {
        assert!(
            verify(
                &host,
                &extension,
                &request,
                &[MessageProof {
                    index: 0,
                    proof: proof.clone()
                }],
                &[3; 32]
            )
            .is_ok()
        );
    }
    Ok(())
}

#[test]
fn invalid_or_linked_signing_keys_fail_closed() -> R {
    let root = tempfile::tempdir()?;
    let path = root.path().join("continuity-signing.key");
    std::fs::write(&path, b"invalid")?;
    assert!(Provenance::open(Some(root.path())).is_err());
    std::fs::remove_file(&path)?;
    let target = root.path().join("target");
    std::fs::write(&target, [0; 32])?;
    std::os::unix::fs::symlink(target, path)?;
    assert!(Provenance::open(Some(root.path())).is_err());
    Ok(())
}
