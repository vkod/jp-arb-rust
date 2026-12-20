//! HMAC-SHA256 helpers shared by the four private REST adapters.
//!
//! Every venue in this crate signs with HMAC-SHA256 and hex-encodes the MAC.
//! The *payload* differs: Binance signs a query string, GMO concatenates
//! timestamp + method + path + body, bitbank uses nonce + path or nonce + body,
//! and Coincheck uses nonce + full URL + body.

use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// HMAC-SHA256(`secret`, `message`) as lowercase hex.
pub fn hmac_sha256_hex(secret: &str, message: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC-SHA256 accepts any key length");
    mac.update(message.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Binance: HMAC of the raw query string (without `signature=`).
pub fn binance_sign(secret: &str, query: &str) -> String {
    hmac_sha256_hex(secret, query)
}

/// GMO Coin: HMAC of `timestamp + method + path + body`.
pub fn gmo_sign(secret: &str, timestamp: &str, method: &str, path: &str, body: &str) -> String {
    hmac_sha256_hex(secret, &format!("{timestamp}{method}{path}{body}"))
}

/// bitbank GET: HMAC of `nonce + path_and_query` (path includes `/v1`).
pub fn bitbank_sign_get(secret: &str, nonce: &str, path_and_query: &str) -> String {
    hmac_sha256_hex(secret, &format!("{nonce}{path_and_query}"))
}

/// bitbank POST: HMAC of `nonce + json_body`.
pub fn bitbank_sign_post(secret: &str, nonce: &str, body: &str) -> String {
    hmac_sha256_hex(secret, &format!("{nonce}{body}"))
}

/// Coincheck: HMAC of `nonce + url + body`.
pub fn coincheck_sign(secret: &str, nonce: &str, url: &str, body: &str) -> String {
    hmac_sha256_hex(secret, &format!("{nonce}{url}{body}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "testsecret";

    #[test]
    fn hmac_matches_independent_vector() {
        assert_eq!(
            hmac_sha256_hex(SECRET, "hello"),
            "a42c77dfc9f228485b5ba4238cb5d46c79c16537cd02834fe7c127ba0e0bb987"
        );
    }

    #[test]
    fn binance_query_signature() {
        let query = "symbol=BTCJPY&side=BUY&type=LIMIT&timeInForce=IOC&quantity=0.01&price=10000000&recvWindow=5000&timestamp=1700000000000";
        assert_eq!(
            binance_sign(SECRET, query),
            "7185d8de96e862dad8028579320b798aeee899ab9c341e9ae5cf88e08302135d"
        );
    }

    #[test]
    fn gmo_get_and_post_signatures() {
        assert_eq!(
            gmo_sign(SECRET, "1700000000000", "GET", "/v1/account/assets", ""),
            "092117ad0f2facd0a5766da9f7598e0d2930a2fecc06b4f9b8868a2690941aff"
        );
        let body = r#"{"symbol":"BTC_JPY","side":"BUY","executionType":"LIMIT","timeInForce":"FAK","price":"10000000","size":"0.01"}"#;
        assert_eq!(
            gmo_sign(SECRET, "1700000000000", "POST", "/v1/order", body),
            "4bb7fd9e2f1c99ec6c394cebec7b72a02f7542daa271b58db29e19fd24a15d39"
        );
    }

    #[test]
    fn bitbank_get_and_post_signatures() {
        assert_eq!(
            bitbank_sign_get(SECRET, "1700000000000", "/v1/user/assets"),
            "1d2ce8b3af4d318360a6cdc002e1adf9f50c3ef1ad82865afa2d89c0b23ec557"
        );
        let body =
            r#"{"pair":"btc_jpy","amount":"0.01","price":"10000000","side":"buy","type":"limit"}"#;
        assert_eq!(
            bitbank_sign_post(SECRET, "1700000000000", body),
            "faa354325fbca184fff2e34454e70523ed89aa2fb2cfbc846aeb5dd96a7812f7"
        );
    }

    #[test]
    fn coincheck_url_signatures() {
        assert_eq!(
            coincheck_sign(
                SECRET,
                "1700000000000",
                "https://coincheck.com/api/accounts/balance",
                ""
            ),
            "ea7a7bc8f2e848f3df4d0c0252bcad82eb4b285dcabb33e13b27684d50f009f5"
        );
        let body = r#"{"pair":"btc_jpy","order_type":"buy","rate":"10000000","amount":"0.01"}"#;
        assert_eq!(
            coincheck_sign(
                SECRET,
                "1700000000000",
                "https://coincheck.com/api/exchange/orders",
                body
            ),
            "8e1a0a62fb4f42c2fdf40679c5dd241301011e61987fe6834242090cc4db3b03"
        );
    }
}
