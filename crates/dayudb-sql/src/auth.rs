//! SCRAM-SHA-256 校验子的生成（用于 `CREATE/ALTER ROLE ... PASSWORD`）。
//!
//! 只保存校验子（salt + iterations + StoredKey + ServerKey），不保存明文口令。

use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use dayudb_catalog::ScramVerifier;

const ITERATIONS: u32 = 4096;

/// 用随机 salt 生成校验子。
#[must_use]
pub fn scram_verifier(password: &str) -> ScramVerifier {
    use rand::RngCore;
    let mut salt = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    scram_verifier_with(password, &salt, ITERATIONS)
}

/// 指定 salt/iterations 生成校验子（测试与 `pg_authid` 往返使用）。
#[must_use]
pub fn scram_verifier_with(password: &str, salt: &[u8], iterations: u32) -> ScramVerifier {
    let mut salted = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut salted);
    let client_key = hmac_sha256(&salted, b"Client Key");
    let stored_key = Sha256::digest(client_key).to_vec();
    let server_key = hmac_sha256(&salted, b"Server Key").to_vec();
    ScramVerifier {
        iterations,
        salt: salt.to_vec(),
        stored_key,
        server_key,
    }
}

/// 解析 `SCRAM-SHA-256$<iter>:<salt>$<stored>:<server>`（`ALTER ROLE ... PASSWORD` 复用
/// `pg_authid` 里的字符串，例如从备份恢复）。
pub fn parse_verifier(text: &str) -> Option<ScramVerifier> {
    let engine = base64::engine::general_purpose::STANDARD;
    let rest = text.strip_prefix("SCRAM-SHA-256$")?;
    let (method, keys) = rest.split_once('$')?;
    let (iterations, salt) = method.split_once(':')?;
    let (stored_key, server_key) = keys.split_once(':')?;
    Some(ScramVerifier {
        iterations: iterations.parse().ok()?,
        salt: engine.decode(salt).ok()?,
        stored_key: engine.decode(stored_key).ok()?,
        server_key: engine.decode(server_key).ok()?,
    })
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifier_roundtrip() {
        let verifier = scram_verifier_with("pencil", b"1234567890123456", 4096);
        let text = verifier.to_pg_string();
        assert!(text.starts_with("SCRAM-SHA-256$4096:"));
        assert_eq!(parse_verifier(&text), Some(verifier));
    }
}
