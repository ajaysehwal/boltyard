//! Secrets of hold invoices.
//!
//! Whoever creates a hold invoice has to remember its secret, the preimage, to settle it later. They
//! are derived from a secret of the node and the invoice's number instead, so there is nothing to
//! store, and they still work after a restart or from another client.

use rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256;

/// Other software can create invoices at the same moment, which moves the number on.
const TOLERANCE: u64 = 16;

/// SHA-256, borrowed from the TLS library to avoid a dependency for it.
pub fn hash(data: &[u8]) -> Vec<u8> {
    let suite = TLS13_AES_128_GCM_SHA256.tls13().expect("a TLS 1.3 suite");
    suite.common.hash_provider.hash(data).as_ref().to_vec()
}

pub fn derive(secret: &str, number: u64) -> Vec<u8> {
    hash(format!("boltyard hold invoice {number} {secret}").as_bytes())
}

/// The preimage of an invoice, or `None` if it was not created by Boltyard.
pub fn find(secret: &str, number: u64, payment_hash: &str) -> Option<Vec<u8>> {
    (number.saturating_sub(TOLERANCE)..=number)
        .rev()
        .map(|n| derive(secret, n))
        .find(|preimage| hex::encode(hash(preimage)) == payment_hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_only_its_own_preimages() {
        assert_eq!(
            hex::encode(hash(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let ours = derive("node", 7);
        let payment_hash = hex::encode(hash(&ours));
        assert_eq!(find("node", 7, &payment_hash), Some(ours.clone()));
        assert_eq!(find("node", 9, &payment_hash), Some(ours));
        assert_eq!(find("node", 6, &payment_hash), None);
        assert_eq!(find("other", 7, &payment_hash), None);
    }
}
