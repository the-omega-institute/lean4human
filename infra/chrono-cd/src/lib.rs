pub mod deploy;
pub mod policy;
pub mod promotion;
pub mod promotion_policy;
pub mod release;
pub mod rollout_policy;
pub mod scope;
pub mod target_policy;

// verus-boundary 60ec4908c21026c829d14732c3d19bc3e04567dcb7b8b14f792d1c7b6cd1312e Configure reqwest with the existing ring provider and WebPKI roots independently of the runner trust store. Disable redirects for deployment and promotion.
fn public_client() -> anyhow::Result<reqwest::blocking::ClientBuilder> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(reqwest::blocking::Client::builder()
        .tls_backend_preconfigured(tls)
        .redirect(reqwest::redirect::Policy::none()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn deployment_client_accepts_the_locked_rustls_backend() {
        super::public_client().unwrap().build().unwrap();
    }
}
