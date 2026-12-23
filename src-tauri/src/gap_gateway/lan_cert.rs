//! Pure-Rust zero-dependency RFC 8410 Ed25519 self-signed X.509 v3 certificate & PKCS#8 DER
//! generator for GAP `offline_lan` hybrid PQC TLS 1.3 (`X25519MLKEM768` + `ML-DSA-65 + Ed25519`).

use std::net::IpAddr;
use std::path::Path;

use gap_core::error::GapResult;
use gap_sec::crypto::{Ed25519SigningKey, blake3_hash};
use gap_server::LanPqcServerMaterial;

use crate::gap_gateway::stores::load_or_create_seed_32;

/// Filename inside `{embedded_dir}` holding the persistent 32-byte Ed25519 TLS leaf key seed.
pub const LAN_PQC_TLS_KEY_FILENAME: &str = "lan_pqc_tls_ed25519.key";

/// Loads (or creates with `0o600` permissions) the persistent Ed25519 seed in `dir` and synthesizes
/// a deterministic self-signed RFC 8410 X.509 v3 certificate chain + PKCS#8 v1 private key DER.
pub fn load_or_create_lan_pqc_material(
    dir: &Path,
    node_id: &str,
    lan_ip: Option<&str>,
) -> GapResult<LanPqcServerMaterial> {
    std::fs::create_dir_all(dir).map_err(|err| {
        gap_core::error::GapError::new(
            gap_core::error::ErrorCode::Internal,
            format!("failed to create LAN TLS dir `{}`: {err}", dir.display()),
        )
    })?;
    let key_path = dir.join(LAN_PQC_TLS_KEY_FILENAME);
    let seed = load_or_create_seed_32(&key_path, "offline LAN TLS Ed25519 key")?;
    build_lan_pqc_material_from_seed(seed, node_id, lan_ip)
}

/// Builds deterministic [`LanPqcServerMaterial`] from a 32-byte Ed25519 seed without any external
/// certificate generation crates.
pub fn build_lan_pqc_material_from_seed(
    seed: [u8; 32],
    node_id: &str,
    lan_ip: Option<&str>,
) -> GapResult<LanPqcServerMaterial> {
    let signing_key = Ed25519SigningKey::from_seed(seed)?;
    let verifying_key = signing_key.verifying_key()?;
    let pub_bytes = verifying_key.as_bytes();

    // RFC 8410 §7 PKCS#8 OneAsymmetricKey (v1) for Ed25519 (OID 1.3.101.112, no parameters).
    let private_key_der = der_sequence(&[
        &der_tlv(0x02, &[0x00]), // version = 0
        &ed25519_alg_id(),
        &der_tlv(0x04, &der_tlv(0x04, &seed)),
    ]);

    let mut serial = [0_u8; 8];
    let serial_hash = blake3_hash(pub_bytes);
    serial.copy_from_slice(&serial_hash[..8]);
    serial[0] = (serial[0] & 0x7f) | 0x01; // positive, non-zero, minimal DER

    let name = der_common_name("omni-music-lan");
    let validity = der_sequence(&[
        &der_tlv(0x17, b"250101000000Z"), // UTCTime 2025-01-01T00:00:00Z
        &der_tlv(0x17, b"450101000000Z"), // UTCTime 2045-01-01T00:00:00Z
    ]);
    let mut spki_bits = Vec::with_capacity(1 + pub_bytes.len());
    spki_bits.push(0x00); // 0 unused bits
    spki_bits.extend_from_slice(pub_bytes);
    let spki = der_sequence(&[&ed25519_alg_id(), &der_tlv(0x03, &spki_bits)]);

    // Extensions: BasicConstraints(CA:FALSE), KeyUsage(digitalSignature), EKU(serverAuth+clientAuth), SAN.
    let bc_ext = der_extension(&[0x55, 0x1d, 0x13], true, &der_sequence(&[]));
    let ku_ext = der_extension(&[0x55, 0x1d, 0x0f], true, &der_tlv(0x03, &[0x07, 0x80]));
    let eku_val = der_sequence(&[
        &der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x01]), // id-kp-serverAuth
        &der_oid(&[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x02]), // id-kp-clientAuth
    ]);
    let eku_ext = der_extension(&[0x55, 0x1d, 0x25], false, &eku_val);

    let mut san_items: Vec<Vec<u8>> = vec![
        der_tlv(0x82, b"localhost"), // dNSName [2]
        der_tlv(0x87, &[127, 0, 0, 1]), // iPAddress [7]
    ];
    let safe_node = sanitize_dns_label(node_id);
    if !safe_node.is_empty() {
        san_items.push(der_tlv(0x82, format!("{safe_node}.omni.local").as_bytes()));
    }
    if let Some(raw_ip) = lan_ip.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(ip) = raw_ip.parse::<IpAddr>() {
            match ip {
                IpAddr::V4(v4) if v4.octets() != [127, 0, 0, 1] => {
                    san_items.push(der_tlv(0x87, &v4.octets()));
                }
                IpAddr::V6(v6) => {
                    san_items.push(der_tlv(0x87, &v6.octets()));
                }
                _ => {}
            }
        }
    }
    let san_refs: Vec<&[u8]> = san_items.iter().map(Vec::as_slice).collect();
    let san_ext = der_extension(&[0x55, 0x1d, 0x11], false, &der_sequence(&san_refs));

    let exts_seq = der_sequence(&[&bc_ext, &ku_ext, &eku_ext, &san_ext]);
    let exts_tagged = der_tlv(0xa3, &exts_seq); // [3] EXPLICIT Extensions

    let tbs_der = der_sequence(&[
        &der_tlv(0xa0, &der_tlv(0x02, &[0x02])), // [0] EXPLICIT version v3 (2)
        &der_tlv(0x02, &serial),
        &ed25519_alg_id(),
        &name,
        &validity,
        &name,
        &spki,
        &exts_tagged,
    ]);

    let sig = signing_key.sign(&tbs_der)?;
    let mut sig_bits = Vec::with_capacity(1 + sig.len());
    sig_bits.push(0x00); // 0 unused bits
    sig_bits.extend_from_slice(&sig);

    let cert_der = der_sequence(&[&tbs_der, &ed25519_alg_id(), &der_tlv(0x03, &sig_bits)]);

    Ok(LanPqcServerMaterial {
        cert_chain_der: vec![cert_der],
        private_key_der,
    })
}

fn sanitize_dns_label(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(63)
        .collect::<String>()
        .trim_matches('-')
        .to_ascii_lowercase()
}

fn ed25519_alg_id() -> Vec<u8> {
    // RFC 8410 §3: AlgorithmIdentifier for Ed25519 omits parameters completely.
    der_sequence(&[&der_oid(&[0x2b, 0x65, 0x70])])
}

fn der_oid(body: &[u8]) -> Vec<u8> {
    der_tlv(0x06, body)
}

fn der_common_name(cn: &str) -> Vec<u8> {
    let atv = der_sequence(&[&der_oid(&[0x55, 0x04, 0x03]), &der_tlv(0x0c, cn.as_bytes())]);
    let rdn = der_tlv(0x31, &atv);
    der_sequence(&[&rdn])
}

fn der_extension(oid_body: &[u8], critical: bool, value_der: &[u8]) -> Vec<u8> {
    let oid = der_oid(oid_body);
    let octets = der_tlv(0x04, value_der);
    if critical {
        let crit = der_tlv(0x01, &[0xff]);
        der_sequence(&[&oid, &crit, &octets])
    } else {
        der_sequence(&[&oid, &octets])
    }
}

fn der_sequence(items: &[&[u8]]) -> Vec<u8> {
    let total: usize = items.iter().map(|s| s.len()).sum();
    let mut body = Vec::with_capacity(total);
    for item in items {
        body.extend_from_slice(item);
    }
    der_tlv(0x30, &body)
}

fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 5 + value.len());
    out.push(tag);
    encode_der_len(value.len(), &mut out);
    out.extend_from_slice(value);
    out
}

fn encode_der_len(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xffff {
        out.push(0x82);
        out.push(((len >> 8) & 0xff) as u8);
        out.push((len & 0xff) as u8);
    } else {
        out.push(0x83);
        out.push(((len >> 16) & 0xff) as u8);
        out.push(((len >> 8) & 0xff) as u8);
        out.push((len & 0xff) as u8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gap_net::{LanPqcAcceptor, LanPqcConfig};
    use gap_sec::pairing::HybridPeerKeypair;
    use std::sync::Arc;
    use tempfile::TempDir;

    #[test]
    fn ed25519_self_signed_der_loads_into_lan_pqc_acceptor() {
        let dir = TempDir::new().unwrap();
        let mat1 = load_or_create_lan_pqc_material(dir.path(), "hub-test01", Some("192.168.1.42"))
            .expect("generate LAN PQC TLS material");
        assert_eq!(mat1.cert_chain_der.len(), 1);
        assert_eq!(mat1.private_key_der.len(), 48);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(dir.path().join(LAN_PQC_TLS_KEY_FILENAME))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Reloading reuses the persisted 0o600 seed deterministically.
        let mat2 = load_or_create_lan_pqc_material(dir.path(), "hub-test01", Some("192.168.1.42"))
            .expect("reload LAN PQC TLS material");
        assert_eq!(mat1.cert_chain_der, mat2.cert_chain_der);
        assert_eq!(mat1.private_key_der, mat2.private_key_der);

        let identity = Arc::new(HybridPeerKeypair::from_seed([0x5a_u8; 32]).unwrap());
        let cfg = LanPqcConfig::new("hub-test01", identity).expect("lan cfg");
        let certs = mat1.cert_chain_der.into_iter().map(Into::into).collect();
        let key = mat1.private_key_der.try_into().expect("private key der");
        let _acceptor =
            LanPqcAcceptor::new(cfg, certs, key).expect("LanPqcAcceptor must accept RFC 8410 DER");
    }
}
