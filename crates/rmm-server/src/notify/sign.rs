//! Standard Webhooks signing (HMAC-SHA256, `v1,<base64>` entries).

use data_encoding::BASE64;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Value of the `webhook-signature` header: one `v1,<b64>` entry per secret,
/// space separated, in the order given (current first, then previous).
pub fn signature_header(msg_id: &str, ts: i64, body: &[u8], secrets: &[&[u8]]) -> String {
    secrets
        .iter()
        .filter_map(|secret| {
            // HMAC accepts any key length, so this never fails in practice.
            let mut mac = Hmac::<Sha256>::new_from_slice(secret).ok()?;
            mac.update(format!("{msg_id}.{ts}.").as_bytes());
            mac.update(body);
            Some(format!(
                "v1,{}",
                BASE64.encode(&mac.finalize().into_bytes())
            ))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "msg_p5jXN8AQM9LWM0D4loKWxJek";
    const BODY: &[u8] = br#"{"test": 2432232314}"#;

    fn secret(whsec: &str) -> Vec<u8> {
        let b64 = whsec.strip_prefix("whsec_").expect("prefix");
        BASE64.decode(b64.as_bytes()).expect("base64")
    }

    #[test]
    fn standard_webhooks_reference_vector() {
        let s = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        assert_eq!(
            signature_header(ID, 1_614_265_330, BODY, &[&s]),
            "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE="
        );
    }

    #[test]
    fn dual_secrets_in_order() {
        let cur = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        let prev = b"previous-secret".to_vec();
        let both = signature_header(ID, 1_614_265_330, BODY, &[&cur, &prev]);
        let parts: Vec<&str> = both.split(' ').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], signature_header(ID, 1_614_265_330, BODY, &[&cur]));
        assert_eq!(
            parts[1],
            signature_header(ID, 1_614_265_330, BODY, &[&prev])
        );
    }

    #[test]
    fn changed_inputs_change_signature() {
        let s = secret("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw");
        let base = signature_header(ID, 1, BODY, &[&s]);
        assert_ne!(base, signature_header(ID, 1, b"{}", &[&s]));
        assert_ne!(base, signature_header(ID, 2, BODY, &[&s]));
        assert_ne!(base, signature_header("other", 1, BODY, &[&s]));
    }

    #[test]
    fn no_secrets_yields_empty() {
        assert_eq!(signature_header(ID, 1, BODY, &[]), "");
    }
}
