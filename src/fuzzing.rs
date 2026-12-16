//! Bounded, reproducible mutation campaigns. No network, GUI, filesystem or vault access.
//! This is mutation fuzzing with acceptance feedback, not coverage-guided fuzzing.

pub(crate) fn campaign(
    name: &str,
    seeds: &[&[u8]],
    maximum: usize,
    mut target: impl FnMut(&[u8]) -> bool,
) {
    let iterations = std::env::var("RDPER_FUZZ_ITERATIONS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2000)
        .clamp(1, 1_000_000);
    let seed = std::env::var("RDPER_FUZZ_SEED")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0x7264706572);
    let mut random = seed
        ^ name.bytes().fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
    if random == 0 {
        random = 1;
    }
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        random as usize
    };
    let mut corpus: Vec<Vec<u8>> = seeds
        .iter()
        .map(|seed| seed[..seed.len().min(maximum)].to_vec())
        .collect();
    assert!(!corpus.is_empty());
    for seed in &corpus {
        target(seed);
    }
    eprintln!(
        "mutation campaign {name}, seed {seed}, iterations {iterations}, max input {maximum}"
    );
    for iteration in 0..iterations {
        let mut input = corpus[next() % corpus.len()].clone();
        for _ in 0..1 + next() % 8 {
            let at = next() % (input.len() + 1);
            match next() % 6 {
                0 if at < input.len() => input[at] ^= 1 << (next() % 8),
                1 => input.truncate(at),
                2 => {
                    let count = (1 + next() % 64).min(maximum - input.len());
                    input.splice(at..at, std::iter::repeat_n(next() as u8, count));
                }
                3 if at < input.len() => {
                    let end = (at + 1 + next() % 8).min(input.len());
                    input[at..end].fill(if next().is_multiple_of(2) { 0xff } else { 0 });
                }
                4 => {
                    let other = &corpus[next() % corpus.len()];
                    input.extend_from_slice(&other[..other.len().min(maximum - input.len())]);
                }
                _ if at < input.len() => input[at] = next() as u8,
                _ => {}
            }
        }
        assert!(input.len() <= maximum);
        if target(&input) && corpus.len() < 64 && iteration.is_multiple_of(8) {
            corpus.push(input);
        }
    }
}

#[test]
fn fuzz_clipboard_text() {
    use crate::clipboard::{TEXT_LIMIT, decode_text};
    campaign(
        "clipboard",
        &[
            b"",
            &[0, 0],
            &[65, 0, 0, 0],
            &[0, 0xd8, 0, 0],
            &[13, 0, 10, 0, 0, 0],
        ],
        4096,
        |bytes| {
            if let Some(text) = decode_text(bytes) {
                assert!(text.len() <= TEXT_LIMIT);
                assert!(!text.contains('\0'));
                true
            } else {
                false
            }
        },
    );
}

#[test]
fn fuzz_display_channel() {
    use ironrdp::{
        core::encode_vec,
        dvc::{
            DrdynvcClient,
            pdu::{
                CapabilitiesRequestPdu, CapsVersion, CreateRequestPdu, DataFirstPdu,
                DrdynvcDataPdu, DrdynvcServerPdu,
            },
        },
        svc::SvcProcessor,
    };
    let name =
        ironrdp::dvc::DvcProcessor::channel_name(&crate::display_channel::BoundedDisplay::new())
            .to_owned();
    let caps = encode_vec(&DrdynvcServerPdu::Capabilities(
        CapabilitiesRequestPdu::new(CapsVersion::V1, None),
    ))
    .unwrap();
    let create = encode_vec(&DrdynvcServerPdu::Create(CreateRequestPdu::new(7, name))).unwrap();
    let data = encode_vec(&DrdynvcServerPdu::Data(DrdynvcDataPdu::DataFirst(
        DataFirstPdu::new(7, 16385, Vec::new()),
    )))
    .unwrap();
    campaign("display", &[b"", &caps, &create, &data], 4096, |bytes| {
        let mut channel = DrdynvcClient::new()
            .with_max_transport_message_size(1024 * 1024)
            .with_dynamic_channel(crate::display_channel::BoundedDisplay::new());
        channel.process(&caps).unwrap();
        channel.process(&create).unwrap();
        channel.process(bytes).is_ok()
    });
}

#[test]
fn fuzz_remmina_metadata() {
    campaign("remmina",&[b"",b"[remmina]\nprotocol=RDP\nserver=lab.example\nusername=alice\npassword=fixture-secret\nsecurity=rdp\n",b"[remmina]\nprotocol=SSH\n"],4096,|bytes| {
        let Ok(text)=std::str::from_utf8(bytes) else{return false;};
        if let Ok(Some(profile))=crate::import::parse(text) {
            assert!(crate::config::Endpoint::parse(&profile.address).is_ok());
            assert!(profile.security != crate::config::Security::Negotiate);
            assert!(!profile.share_clipboard);
            assert!(serde_json::to_value(&profile).unwrap().get("password").is_none());
            true
        }else{false}
    });
}

#[test]
fn fuzz_portable_contacts() {
    let profile = crate::config::Profile {
        address: "lab.example".into(),
        username: "alice".into(),
        ..Default::default()
    };
    let valid = crate::contacts::encode(&[profile]).unwrap();
    campaign(
        "contacts",
        &[
            b"",
            b"{}",
            &valid,
            b"{\"contacts\":[{\"password\":\"fixture-secret\"}]}",
        ],
        4096,
        |bytes| {
            if let Ok(profiles) = crate::contacts::decode(bytes) {
                assert!(profiles.len() <= 1000);
                let mut ids = std::collections::HashSet::new();
                for profile in &profiles {
                    assert!(ids.insert(profile.id));
                    assert!(
                        !profile.remember_password
                            && !profile.share_clipboard
                            && profile.last_connected.is_none()
                    );
                    assert!(crate::config::Endpoint::parse(&profile.address).is_ok());
                }
                assert!(crate::contacts::encode(&profiles).is_ok());
                true
            } else {
                false
            }
        },
    );
}

#[test]
fn fuzz_cursor_updates() {
    use ironrdp::{
        core::{decode, encode_vec},
        graphics::pointer::{DecodedPointer, PointerBitmapTarget},
        pdu::pointer::{ColorPointerAttribute, Point16, PointerAttribute},
    };
    let valid = encode_vec(&PointerAttribute {
        xor_bpp: 32,
        color_pointer: ColorPointerAttribute {
            cache_index: 0,
            hot_spot: Point16 { x: 0, y: 0 },
            width: 2,
            height: 2,
            and_mask: &[0, 0, 0, 0],
            xor_mask: &[255; 16],
        },
    })
    .unwrap();
    let mut budget = crate::cursor::Budget::default();
    let mut retained = Vec::new();
    campaign("cursor", &[b"", &valid, &[255; 32]], 4096, |bytes| {
        let Ok(pointer) = decode::<PointerAttribute<'_>>(bytes) else {
            return false;
        };
        // Fuzz the decoder within the application's declared shape limit.
        // The application retains a separate cache budget; this does not prove
        // all dependency allocations are bounded before that admission check.
        if pointer.color_pointer.width > 512 || pointer.color_pointer.height > 512 {
            return false;
        }
        let Ok(pointer) =
            DecodedPointer::decode_pointer_attribute(&pointer, PointerBitmapTarget::Accelerated)
        else {
            return false;
        };
        let pointer = std::sync::Arc::new(pointer);
        let accepted = budget.admit(&pointer).is_ok();
        if accepted {
            assert_eq!(
                pointer.bitmap_data.len(),
                usize::from(pointer.width) * usize::from(pointer.height) * 4
            );
            retained.push(pointer);
        }
        if retained.len() >= 64 {
            retained.clear();
        }
        accepted
    });
}

#[test]
fn fuzz_clipboard_pdus_without_focus() {
    use ironrdp::{cliprdr::CliprdrClient, svc::SvcProcessor};
    use std::sync::{Arc, atomic::AtomicBool};
    campaign(
        "clipboard_pdus",
        &[
            b"",
            &[1, 0, 0, 0, 0, 0, 0, 0],
            &[5, 0, 1, 0, 4, 0, 0, 0, 65, 0, 0, 0],
            &[255; 16],
        ],
        4096,
        |bytes| {
            let (tx, mut rx) = tokio::sync::mpsc::channel(16);
            let mut client = CliprdrClient::new(Box::new(crate::clipboard::Backend::new(
                tx,
                Arc::new(AtomicBool::new(false)),
            )));
            let accepted = client.process(bytes).is_ok();
            while let Ok(action) = rx.try_recv() {
                assert!(!matches!(
                    action,
                    crate::clipboard::Action::RemoteText(_)
                        | crate::clipboard::Action::PasteReady
                        | crate::clipboard::Action::RequestRemote
                ));
            }
            accepted
        },
    );
}
