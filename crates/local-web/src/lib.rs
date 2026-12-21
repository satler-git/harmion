//! Loopback HTTPS identity shared by native browser-facing applications.
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use std::io::{self, Error};

fn transport(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    io::Error::other(error)
}

/// The `ring` crypto backend is kept deliberately: rustls 0.23.48 deprecated
/// `crypto::ring::default_provider` because `ring` has no post-quantum
/// algorithms, and this backend exposes no other provider constructor.
/// Switching to `aws-lc-rs` for post-quantum support is a separate decision.
#[allow(deprecated)]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Separate browser trust root and loopback-only server identity.
///
/// The root lives for ten years and the leaf for one; the root key is kept so the
/// leaf can be re-signed in place instead of forcing a new browser trust step
/// (AC-4).
pub struct BrowserTls {
    pub root_der: Vec<u8>,
    pub leaf_der: Vec<u8>,
    pub private_key_der: Vec<u8>,
    pub root_key_der: Vec<u8>,
    /// Unix seconds at which `leaf_der` stops being valid.
    pub leaf_not_after: i64,
}

impl BrowserTls {
    pub fn generate(label: &str) -> Result<Self, Error> {
        use rcgen::{
            BasicConstraints, CidrSubnet, DnType, GeneralSubtree, IsCa, KeyUsagePurpose,
            NameConstraints,
        };
        let root_key = rcgen::KeyPair::generate().map_err(transport)?;
        let mut root = rcgen::CertificateParams::default();
        root.distinguished_name
            .push(DnType::CommonName, format!("Harmion {label}"));
        root.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        root.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        root.name_constraints = Some(NameConstraints {
            permitted_subtrees: vec![GeneralSubtree::IpAddress(CidrSubnet::V4(
                [127, 0, 0, 1],
                [255; 4],
            ))],
            excluded_subtrees: vec![GeneralSubtree::DnsName(String::new())],
        });
        let now = time::OffsetDateTime::now_utc();
        root.not_before = now - time::Duration::minutes(5);
        root.not_after = now + time::Duration::days(3650);
        let root_der = root
            .self_signed(&root_key)
            .map_err(transport)?
            .der()
            .to_vec();
        let root_key_der = root_key.serialize_der();
        let issuer = rcgen::Issuer::new(root, root_key);
        let key = rcgen::KeyPair::generate().map_err(transport)?;
        let mut leaf =
            rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).map_err(transport)?;
        leaf.distinguished_name
            .push(DnType::CommonName, format!("Harmion {label} loopback"));
        leaf.not_before = now - time::Duration::minutes(5);
        leaf.not_after = now + time::Duration::days(365);
        leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        leaf.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        leaf.use_authority_key_identifier_extension = true;
        let leaf_der = leaf
            .signed_by(&key, &issuer)
            .map_err(transport)?
            .der()
            .to_vec();
        Ok(Self {
            root_der,
            leaf_der,
            private_key_der: key.serialize_der(),
            root_key_der,
            leaf_not_after: (now + time::Duration::days(365)).unix_timestamp(),
        })
    }

    /// Re-sign a fresh leaf under this identity's existing root. The browser
    /// already trusts the root, so the admin UI renews without a new trust step
    /// (AC-4).
    pub fn renew_leaf(&self, label: &str) -> Result<Self, Error> {
        use rcgen::{DnType, ExtendedKeyUsagePurpose, KeyUsagePurpose};
        let root_key = {
            use rustls::pki_types::PrivateKeyDer;
            let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.root_key_der.clone()));
            // `KeyPair::generate` uses the ring backend's default curve.
            rcgen::KeyPair::from_der_and_sign_algo(&key_der, &rcgen::PKCS_ECDSA_P384_SHA384)
                .map_err(transport)?
        };
        let ca = CertificateDer::from(self.root_der.clone());
        let issuer = rcgen::Issuer::from_ca_cert_der(&ca, root_key).map_err(transport)?;
        let key = rcgen::KeyPair::generate().map_err(transport)?;
        let now = time::OffsetDateTime::now_utc();
        let mut leaf =
            rcgen::CertificateParams::new(vec!["127.0.0.1".into()]).map_err(transport)?;
        leaf.distinguished_name
            .push(DnType::CommonName, format!("Harmion {label} loopback"));
        leaf.not_before = now - time::Duration::minutes(5);
        leaf.not_after = now + time::Duration::days(365);
        leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf.use_authority_key_identifier_extension = true;
        let leaf_der = leaf
            .signed_by(&key, &issuer)
            .map_err(transport)?
            .der()
            .to_vec();
        Ok(Self {
            root_der: self.root_der.clone(),
            leaf_der,
            private_key_der: key.serialize_der(),
            root_key_der: self.root_key_der.clone(),
            leaf_not_after: (now + time::Duration::days(365)).unix_timestamp(),
        })
    }

    pub fn server_config(&self) -> Result<ServerConfig, Error> {
        RootCertStore::empty()
            .add(CertificateDer::from(self.root_der.clone()))
            .map_err(transport)?;
        let leaf = CertificateDer::from(self.leaf_der.clone());
        let key = PrivatePkcs8KeyDer::from(self.private_key_der.clone());
        ServerConfig::builder_with_provider(crypto_provider().into())
            .with_safe_default_protocol_versions()
            .map_err(transport)?
            .with_no_client_auth()
            .with_single_cert(vec![leaf], key.into())
            .map_err(transport)
    }

    pub fn root_pem(&self) -> String {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let encoded = STANDARD.encode(&self.root_der);
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for row in encoded.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(row).expect("base64 is ASCII"));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        pem
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renew_leaf_keeps_the_root_and_serves_a_new_leaf() {
        let identity = BrowserTls::generate("Test").unwrap();
        let root = identity.root_der.clone();
        let leaf = identity.leaf_der.clone();
        let renewed = identity.renew_leaf("Test").unwrap();
        assert_eq!(
            renewed.root_der, root,
            "the browser trust root must not change"
        );
        assert_ne!(renewed.leaf_der, leaf, "the leaf must be re-signed");
        assert_eq!(renewed.root_key_der, identity.root_key_der);
        assert!(renewed.leaf_not_after >= identity.leaf_not_after);
        renewed.server_config().unwrap();
        assert!(renewed.root_pem().contains("BEGIN CERTIFICATE"));
    }
}
