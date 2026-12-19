//! The fourth milestone, end to end: a public listener over TLS serves a caller that holds a user token alone,
//! two users of one client are counted apart by a quota, and the tenant of a user reaches the Responder.
//!
//! Run it with `just demo`, which runs it after the third milestone's demo. It starts a Redis container, an
//! identity provider of its own and one `ostrel serve` process whose listeners are `internal`, in plaintext,
//! and `public`, which terminates TLS and requires no client token. A Responder of the Passports contract
//! (written frame by frame, so that it can print what it is told of the caller) serves on `internal`; then:
//!
//! 1. a caller with no client credentials reaches `public` over TLS with a user token alone, and the Responder
//!    is told the user and the tenant that the token named;
//! 2. the same client, through `internal`, calls `Passports/Reserve` for two users. The op holds one call in
//!    flight for each `user.subject`: the first user's second call is throttled while the second user's first
//!    call is admitted.

use std::error::Error;
use std::path::Path;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::example_contract;
use ostrel_contract_fixtures::passport_contract::{self, Passports, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::issuer::{Issuer, now_seconds};
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header, hello};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, GrantInvocations, InvokeClientFrame, InvokeServerFrame, Outcome, Register,
    Result as WireResult, SessionClientFrame, SessionServerFrame, invoke_client_frame,
    invoke_server_frame, result as wire_result, session_client_frame, session_server_frame,
};
use prost::Message as _;
use serde_json::json;

type Session = RawStream<SessionClientFrame, SessionServerFrame>;
type Call = RawStream<InvokeClientFrame, InvokeServerFrame>;

const AUDIENCE: &str = "ostrel-api";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    say("starting Redis, an identity provider and one node with a plaintext and a TLS listener");
    let idp = Issuer::start().await?;
    let directory = std::env::temp_dir().join(format!("ostrel-m4-demo-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir_all(&directory)?;
    let (cert, key) = certificate(&directory)?;
    let cluster = started_cluster(&idp, &cert, &key).await?;
    let node = cluster.node(0);
    let public = node
        .listener_endpoint("public", "https")
        .ok_or("the node did not say which port it took for `public`")?;
    say(&format!("  internal (plaintext): {}", node.data_endpoint()));
    say(&format!("  public (TLS, no client token): {public}"));

    say("registering a Responder of the Passports contract on `internal`");
    let mut session = open_session(&cluster.raw_client(0).await?).await?;
    let reg_id = register(&mut session).await?;
    grant(&mut session, &reg_id, 3).await?;

    say("1. a caller holding a user token alone calls Passports/Greet over TLS");
    let alone = RawClient::without_credentials_over_tls(&public, &cert)?;
    let mut call = alone.invoke();
    send_header(
        &mut call,
        header(Passports::GREET, "visit-1", &token(&idp, "alice", "acme")?),
    )
    .await?;
    let told = invocation(&mut session).await?;
    say(&format!(
        "  the Responder is told: user {:?}, tenant {:?}, client {:?}",
        told.user.as_ref().map_or_default(|user| user.id.as_str()),
        told.tenant,
        told.client
            .as_ref()
            .map_or_default(|client| client.id.as_str()),
    ));
    answer(&mut session, &told).await?;
    let outcome = final_of(&mut call).await?;
    say(&format!("  the caller is told {:?}", outcome.code()));

    say("2. the same client calls Passports/Reserve for two users through `internal`");
    let client = cluster.raw_client(0).await?;
    let mut alices_first = client.invoke();
    send_header(
        &mut alices_first,
        header(Passports::RESERVE, "a-1", &token(&idp, "alice", "acme")?),
    )
    .await?;
    let held = invocation(&mut session).await?;
    let mut alices_second = client.invoke();
    send_header(
        &mut alices_second,
        header(Passports::RESERVE, "a-2", &token(&idp, "alice", "acme")?),
    )
    .await?;
    let throttled = final_of(&mut alices_second).await?;
    say(&format!(
        "  alice's second call, while her first runs: {:?}",
        throttled.code()
    ));
    let mut bobs = client.invoke();
    send_header(
        &mut bobs,
        header(Passports::RESERVE, "b-1", &token(&idp, "bob", "globex")?),
    )
    .await?;
    let admitted = invocation(&mut session).await?;
    say(&format!(
        "  bob's first call, at the same time: admitted, the Responder is told user {:?} in tenant {:?}",
        admitted
            .user
            .as_ref()
            .map_or_default(|user| user.id.as_str()),
        admitted.tenant
    ));
    answer(&mut session, &held).await?;
    answer(&mut session, &admitted).await?;
    final_of(&mut alices_first).await?;
    final_of(&mut bobs).await?;
    say("done");
    Ok(())
}

async fn started_cluster(idp: &Issuer, cert: &Path, key: &Path) -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    let mut options = ClusterOptions::new(
        path_text(&target.join("ostrel-e2e-node"))?,
        path_text(&target.join("ostrel-e2e-responder"))?,
        1,
    );
    options.extra = Extra {
        auth_lines: vec![format!(
            "  user:\n    issuers:\n      - name: idp\n        issuer: {}\n        jwks_uri: {}\n        audiences: [{AUDIENCE}]\n        attributes:\n          subject: claims.sub\n          tenant: claims.tenant\n        required_attributes: [subject]",
            idp.issuer(),
            idp.jwks_uri()
        )],
        more_listeners: vec![format!(
            "  - name: public\n    kind: grpc\n    bind: 127.0.0.1:0\n    require_client_auth: false\n    tls:\n      cert_file: {}\n      key_file: {}\n",
            cert.display(),
            key.display()
        )],
        ..Extra::default()
    };
    let cluster = Cluster::start(options).await?;
    say("pushing the contracts through node 0");
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        ("acme.billing.v1", billing_contract::DESCRIPTOR_SET),
        (
            passport_contract::PACKAGE,
            passport_contract::DESCRIPTOR_SET,
        ),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!("  {package}: HTTP {}", pushed.status));
    }
    Ok(cluster)
}

fn certificate(
    directory: &Path,
) -> Result<(std::path::PathBuf, std::path::PathBuf), Box<dyn Error>> {
    let issued = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
    let (cert, key) = (directory.join("cert.pem"), directory.join("key.pem"));
    std::fs::write(&cert, issued.cert.pem())?;
    std::fs::write(&key, issued.signing_key.serialize_pem())?;
    Ok((cert, key))
}

fn token(idp: &Issuer, subject: &str, tenant: &str) -> Result<String, Box<dyn Error>> {
    let now = now_seconds()?;
    Ok(idp.mint(&json!({
        "iss": idp.issuer(), "aud": AUDIENCE, "sub": subject, "tenant": tenant,
        "iat": now, "exp": now + 3600,
    }))?)
}

fn header(op: &str, visit_id: &str, token: &str) -> CallHeader {
    let visit = pb::Visit {
        visit_id: visit_id.to_owned(),
    };
    CallHeader {
        on_behalf_of: token.to_owned(),
        ..call_header(op, visit.encode_to_vec())
    }
}

async fn send_header(call: &mut Call, header: CallHeader) -> Result<(), Box<dyn Error>> {
    call.send(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    })
    .await?;
    Ok(())
}

/// The outcome the call ends with, ignoring the frames before it.
async fn final_of(call: &mut Call) -> Result<Outcome, Box<dyn Error>> {
    loop {
        match call.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Final(done)) => {
                return done
                    .outcome
                    .ok_or_else(|| "a final frame with no outcome".into());
            }
            Some(_other) => {}
            None => return Err("the call ended with no outcome".into()),
        }
    }
}

async fn open_session(raw: &RawClient) -> Result<Session, Box<dyn Error>> {
    let mut session = raw.session();
    session.send(hello()).await?;
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::Welcome(_)) => return Ok(session),
            Some(_other) => {}
            None => return Err("the session ended before it was welcomed".into()),
        }
    }
}

async fn register(session: &mut Session) -> Result<String, Box<dyn Error>> {
    let registration = Register {
        reg_ref: "demo".to_owned(),
        group: "passports".to_owned(),
        ops: vec![Passports::GREET.to_owned(), Passports::RESERVE.to_owned()],
        capacity: 3,
        descriptor_set: passport_contract::DESCRIPTOR_SET.to_vec(),
        descriptor_hash: passport_contract::CONTENT_HASH.to_owned(),
        ..Register::default()
    };
    session
        .send(SessionClientFrame {
            frame: Some(session_client_frame::Frame::Register(registration)),
        })
        .await?;
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::Registered(registered)) => {
                return Ok(registered.reg_id);
            }
            Some(session_server_frame::Frame::RegisterFailed(failed)) => {
                return Err(format!("the registration was refused: {failed:?}").into());
            }
            Some(_other) => {}
            None => return Err("the session ended before the registration was answered".into()),
        }
    }
}

async fn grant(session: &mut Session, reg_id: &str, n: u32) -> Result<(), Box<dyn Error>> {
    session
        .send(SessionClientFrame {
            frame: Some(session_client_frame::Frame::Grant(GrantInvocations {
                reg_id: reg_id.to_owned(),
                n,
            })),
        })
        .await?;
    Ok(())
}

async fn invocation(
    session: &mut Session,
) -> Result<ostrel_gateway_proto::ostrel::gateway::v1::Invocation, Box<dyn Error>> {
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::Invocation(invocation)) => return Ok(invocation),
            Some(_other) => {}
            None => return Err("the session ended before an invocation".into()),
        }
    }
}

async fn answer(
    session: &mut Session,
    invocation: &ostrel_gateway_proto::ostrel::gateway::v1::Invocation,
) -> Result<(), Box<dyn Error>> {
    let pass = pb::Pass {
        visit_id: "done".to_owned(),
    };
    session
        .send(SessionClientFrame {
            frame: Some(session_client_frame::Frame::Result(WireResult {
                r#ref: invocation.r#ref.clone(),
                result: Some(wire_result::Result::Payload(pass.encode_to_vec())),
            })),
        })
        .await?;
    Ok(())
}

fn path_text(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str().ok_or_else(|| "a path is not text".into())
}

#[expect(
    clippy::print_stdout,
    reason = "a demo tells what it does on the standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
