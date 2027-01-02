//! The certificate of `*.tunnel.<domain>`, from Let's Encrypt, with the DNS of the domain as
//! proof. The key is made here. A wildcard, so the public lists of certificates do not show
//! the names of tunnels.

use std::time::Duration;

use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, NewAccount,
    NewOrder, OrderStatus, RetryPolicy,
};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;
use zeroize::Zeroizing;

use super::keys::Keys;
use crate::cmd::drive::{Coded, coded};

/// Where the proof goes.
pub trait Dns {
    /// Only this account may get certificates for names below `zone`, and only with DNS as proof.
    /// Without it, whoever runs the relay could get one: they own its address.
    fn only(&self, zone: &str, account: &str) -> Result<(), Coded>;
    /// Sets the TXT record `name` and returns when the world can see it.
    fn prove(&self, name: &str, value: &str) -> Result<(), Coded>;
    fn forget(&self, name: &str);
}

/// Another ACME server on this computer, for tests: its address and its root certificate.
fn server() -> (String, Option<String>) {
    let var = |n| std::env::var(n).ok().filter(|v: &String| !v.is_empty());
    match var("MAGIC_TUNNEL_ACME") {
        Some(url) if url.starts_with("https://localhost:") => (url, var("MAGIC_TUNNEL_ACME_CA")),
        _ => (
            "https://acme-v02.api.letsencrypt.org/directory".into(),
            None,
        ),
    }
}

fn fail(e: impl std::fmt::Display) -> Coded {
    coded(1, format!("Let's Encrypt: {e}"))
}

/// Puts a new key and certificate for `*.zone` into `keys`.
pub fn issue(zone: &str, keys: &mut Keys, dns: &dyn Dns) -> Result<(), Coded> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(fail)?
        .block_on(order(zone, keys, dns))
}

async fn order(zone: &str, keys: &mut Keys, dns: &dyn Dns) -> Result<(), Coded> {
    let (url, root) = server();
    let builder = match &root {
        Some(pem) => Account::builder_with_root(pem),
        None => Account::builder(),
    }
    .map_err(fail)?;
    let account = match serde_json::from_str::<AccountCredentials>(&keys.account) {
        Ok(known) => builder.from_credentials(known).await.map_err(fail)?,
        Err(_) => {
            let new = NewAccount {
                contact: &[],
                terms_of_service_agreed: true,
                only_return_existing: false,
            };
            let (account, known) = builder.create(&new, url, None).await.map_err(fail)?;
            keys.account = Zeroizing::new(serde_json::to_string(&known).map_err(fail)?);
            account
        }
    };
    dns.only(zone, account.id())?;
    let wildcard = format!("*.{zone}");
    let mut order = account
        .new_order(&NewOrder::new(&[Identifier::Dns(wildcard.clone())]))
        .await
        .map_err(fail)?;
    let record = format!("_acme-challenge.{zone}");
    let done = validate(&mut order, &record, dns).await;
    dns.forget(&record);
    done?;

    let key = rcgen::KeyPair::generate().map_err(fail)?;
    let mut params = rcgen::CertificateParams::new(vec![wildcard]).map_err(fail)?;
    params.distinguished_name = rcgen::DistinguishedName::new();
    let request = params.serialize_request(&key).map_err(fail)?;
    order.finalize_csr(request.der()).await.map_err(fail)?;
    let pem = order.poll_certificate(&patience()).await.map_err(fail)?;
    let chain: Vec<Vec<u8>> = CertificateDer::pem_slice_iter(pem.as_bytes())
        .filter_map(|c| c.ok().map(|c| c.to_vec()))
        .collect();
    if chain.is_empty() {
        return Err(fail("no certificate in the answer"));
    }
    keys.key = Zeroizing::new(key.serialize_der());
    keys.chain = chain;
    Ok(())
}

fn patience() -> RetryPolicy {
    RetryPolicy::new()
        .initial_delay(Duration::from_secs(1))
        .backoff(1.5)
        .timeout(Duration::from_secs(120))
}

async fn validate(
    order: &mut instant_acme::Order,
    record: &str,
    dns: &dyn Dns,
) -> Result<(), Coded> {
    let mut all = order.authorizations();
    while let Some(one) = all.next().await {
        let mut one = one.map_err(fail)?;
        if one.status == AuthorizationStatus::Valid {
            continue;
        }
        let mut challenge = one
            .challenge(ChallengeType::Dns01)
            .ok_or_else(|| fail("it does not offer a proof by DNS"))?;
        dns.prove(record, &challenge.key_authorization().dns_value())?;
        challenge.set_ready().await.map_err(fail)?;
    }
    match order.poll_ready(&patience()).await.map_err(fail)? {
        OrderStatus::Ready | OrderStatus::Valid => Ok(()),
        _ => {
            let mut why = String::new();
            let mut all = order.authorizations();
            while let Some(Ok(mut one)) = all.next().await {
                if let Ok(state) = one.refresh().await {
                    for c in &state.challenges {
                        if let Some(e) = &c.error {
                            why = e.to_string();
                        }
                    }
                }
            }
            Err(fail(format!("the proof was not accepted. {why}")))
        }
    }
}
