//! One cluster of three nodes that encrypts, serving a call of every pattern at once, and the scan that tells
//! whether anything of those calls is readable in its Redis.

use std::error::Error;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use ostrel_contract_fixtures::broadcast_contract;
use ostrel_contract_fixtures::forms_contract;
use ostrel_contract_fixtures::passport_contract;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::descriptors::Contract;
use ostrel_e2e::issuer::Issuer;
use ostrel_gateway_proto::ostrel::OpOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::{CallHeader, TraceContext};

use crate::http_support::{PRIVATE_LISTENER, Web, http_listener};
use crate::m7_acceptance::{SAMPLED_TRACE, contains, crypto_section, encrypted_window};
use crate::stream_capability::streaming_billing;
use crate::stream_invocation::windowed;
use crate::support::{
    BILLING_PACKAGE, LONGEST_CALL, cluster_with, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};
use crate::user_support::user_auth_lines;

/// The metadata key every call of the scenario carries; its prefix is the one a call may use by default.
pub(crate) const METADATA_KEY: &str = "x-ostrel-meta-note";

/// The length of the windows of a marker the scan looks for.
const WINDOW: usize = 8;

/// A marker that no other part of the keyspace spells: its number tells it from the others.
pub(crate) fn marker(number: u8) -> String {
    format!("Zq{number:02}Xk9-mQ{number:02}vL7")
}

/// One protected field of one call, as the scan names it.
pub(crate) struct Field {
    pub(crate) what: String,
    whole: Vec<u8>,
    windowed: Vec<u8>,
}

impl Field {
    /// A field whose every 8-byte window is as telling as the whole.
    pub(crate) fn new(what: &str, text: &str) -> Self {
        Self {
            what: what.to_owned(),
            whole: text.as_bytes().to_vec(),
            windowed: text.as_bytes().to_vec(),
        }
    }

    /// A user attribute as a plaintext record keeps it: its key, its value's tag and length, and the value. The
    /// value alone is also the user's identity, which the call's scope and the caller's identity keep readable,
    /// so only the windows that reach into the key, the tag or the length are searched.
    pub(crate) fn attribute(what: &str, encoded: Vec<u8>) -> Self {
        const BEFORE_THE_VALUE: usize = 9;
        // The windows that start at the key or at the tag reach into them; the one that starts at the length
        // is the length of any string field of the identity.
        let windowed = encoded
            .iter()
            .copied()
            .take(BEFORE_THE_VALUE - 1 + WINDOW - 1)
            .collect();
        Self {
            what: what.to_owned(),
            whole: encoded,
            windowed,
        }
    }

    /// A token: its header is the same in every token, so only its signature is searched by windows.
    pub(crate) fn token(what: &str, token: &str) -> Self {
        let signature = token.rsplit('.').next().unwrap_or(token);
        Self {
            what: what.to_owned(),
            whole: token.as_bytes().to_vec(),
            windowed: signature.as_bytes().to_vec(),
        }
    }
}

fn hex(bytes: &[u8], upper: bool) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|byte| {
            if upper {
                format!("{byte:02X}")
            } else {
                format!("{byte:02x}")
            }
            .into_bytes()
        })
        .collect()
}

/// The base64 characters of `bytes` that no neighbour changes, at each of the three alignments `bytes` can have
/// in a longer message, in the standard and in the URL-safe alphabet.
fn base64_spellings(bytes: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    let mut spellings = Vec::new();
    for lead in 0..3_usize {
        let mut padded = vec![0_u8; lead];
        padded.extend_from_slice(bytes);
        let from = (lead * 8).div_ceil(6);
        let to = (padded.len() * 8) / 6;
        for (name, encoded) in [
            ("base64", STANDARD_NO_PAD.encode(&padded)),
            ("base64url", URL_SAFE_NO_PAD.encode(&padded)),
        ] {
            if let Some(part) = encoded.get(from..to).filter(|part| !part.is_empty()) {
                spellings.push((name, part.as_bytes().to_vec()));
            }
        }
    }
    spellings
}

/// What of `field` `dump` shows: the whole, its hex, its base64, or any 8-byte window of it.
pub(crate) fn readable_of(dump: &[u8], field: &Field) -> Vec<String> {
    let mut seen = Vec::new();
    let mut spellings = vec![
        ("whole", field.whole.clone()),
        ("hex", hex(&field.whole, false)),
        ("HEX", hex(&field.whole, true)),
    ];
    spellings.extend(base64_spellings(&field.whole));
    for (name, spelling) in spellings {
        if contains(dump, &spelling) {
            seen.push(format!("{} as {name}", field.what));
        }
    }
    for window in field.windowed.windows(WINDOW) {
        if contains(dump, window) {
            seen.push(format!(
                "{}: the window {:?}",
                field.what,
                String::from_utf8_lossy(window)
            ));
        }
    }
    seen
}

/// A header carrying what the scenario checks on every call: a sampled trace, a custom metadata value and the
/// longest call a node takes.
pub(crate) fn sealed(header: CallHeader, note: &str) -> Result<CallHeader, Box<dyn Error>> {
    Ok(CallHeader {
        trace: Some(TraceContext {
            traceparent: SAMPLED_TRACE.to_owned(),
            ..TraceContext::default()
        }),
        metadata: [(METADATA_KEY.to_owned(), note.to_owned())].into(),
        timeout: Some(prost_types::Duration::try_from(LONGEST_CALL)?),
        ..header
    })
}

/// The contracts the cluster serves whose ops the scenario changed: every op that takes a user's call forwards
/// the token of its call.
pub(crate) struct Contracts {
    pub(crate) billing: Contract,
    pub(crate) forms: Contract,
    pub(crate) notices: Contract,
}

fn windowed_encrypting(options: &mut OpOptions, encrypting: bool) {
    if encrypting {
        encrypted_window(options);
    } else {
        windowed(options);
    }
}

fn forwarding_token(options: &mut OpOptions) {
    options.forward_token = Some(true);
}

/// Three nodes on a manual clock whose every op encrypts under the static key provider with the key file `keys`,
/// or encrypts nothing where there is none, serving over gRPC and HTTP, with the contracts of Passports,
/// Bookings, Notices and the streaming billing ops.
pub(crate) async fn cluster_of_every_pattern(
    keys: Option<&Path>,
    idp: &Issuer,
) -> Result<(Cluster, Contracts), Box<dyn Error>> {
    let mut options = on_a_manual_clock(3);
    options.extra.options.encrypt_payloads = keys.is_some();
    options.extra.sections = keys
        .map(crypto_section)
        .into_iter()
        .chain(["observability:\n  trace_user_attributes: [subject]\n".to_owned()])
        .collect();
    options.extra.auth_lines = user_auth_lines(idp, &["subject"]);
    options.extra.listener_require_client_auth = Some(true);
    options.extra.interference = true;
    options.extra.more_listeners = vec![
        http_listener(&Web::of_clients()),
        PRIVATE_LISTENER.to_owned(),
    ];
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let contracts = Contracts {
        billing: streaming_billing()?
            .with_op_options("Invoices", "Watch", |options| {
                windowed_encrypting(options, keys.is_some());
            })?
            .with_op_options("Invoices", "Chat", |options| {
                windowed_encrypting(options, keys.is_some());
                forwarding_token(options);
            })?,
        forms: Contract::of(forms_contract::DESCRIPTOR_SET)?.with_op_options(
            "Bookings",
            "Hold",
            forwarding_token,
        )?,
        notices: Contract::of(broadcast_contract::DESCRIPTOR_SET)?.with_op_options(
            "Notices",
            "Announce",
            forwarding_token,
        )?,
    };
    for (package, descriptor_set) in [
        (
            passport_contract::PACKAGE,
            passport_contract::DESCRIPTOR_SET,
        ),
        (
            forms_contract::PACKAGE,
            contracts.forms.descriptor_set.as_slice(),
        ),
        (
            broadcast_contract::PACKAGE,
            contracts.notices.descriptor_set.as_slice(),
        ),
        (BILLING_PACKAGE, contracts.billing.descriptor_set.as_slice()),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        assert_eq!(pushed.status, 200, "{package}: {:?}", pushed.body);
    }
    Ok((cluster, contracts))
}
