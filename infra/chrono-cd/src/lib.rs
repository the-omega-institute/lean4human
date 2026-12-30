pub mod deploy;
pub mod policy;
pub mod promotion;
pub mod promotion_policy;
pub mod release;
pub mod rollout_policy;
pub mod scope;
pub mod target_policy;

// verus-boundary 57ea4f0cabf3d47be1bdf7606bc5db225f8844f1285d783782fe86d2b01d9878 Configure reqwest with AWS-LC and the existing WebPKI roots independently of the runner trust store. Disable redirects for deployment and promotion.
fn public_client() -> anyhow::Result<reqwest::blocking::ClientBuilder> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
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
