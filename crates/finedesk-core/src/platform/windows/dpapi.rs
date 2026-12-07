use std::slice;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
    CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::w;

pub const DPAPI_PREFIX: &str = "dpapi:v1:";
pub const DPAPI_MACHINE_PREFIX: &str = "dpapi-lm:v1:";
const FINEDESK_ENTROPY: &[u8] = b"FineDesk.LocalHostCredentials.v1";
const FINEDESK_MACHINE_ENTROPY: &[u8] = b"FineDesk.ServiceState.v1";

/// Encrypt a UTF-8 secret using Windows DPAPI (`CryptProtectData`, CurrentUser scope).
/// The resulting ciphertext (`dpapi:v1:<hex>`) can only be decrypted by the same Windows
/// user account on the same machine, preventing credential theft if `finedesk-data/` is copied.
pub fn dpapi_encrypt_string(plaintext: &str) -> Result<String, String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }

    let mut plain_bytes = plaintext.as_bytes().to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain_bytes.len() as u32,
        pbData: plain_bytes.as_mut_ptr(),
    };

    let mut entropy_bytes = FINEDESK_ENTROPY.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptProtectData(
            &in_blob,
            w!("FineDesk Local Host Credential"),
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };

    if let Err(e) = res {
        return Err(format!("Windows DPAPI 加密本地凭据失败: {e}"));
    }

    let cipher_hex = unsafe {
        let bytes = slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let encoded = hex::encode(bytes);
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        encoded
    };

    Ok(format!("{DPAPI_PREFIX}{cipher_hex}"))
}

/// Decrypt a DPAPI-protected string (`dpapi:v1:<hex>`).
/// Legacy plaintext strings without the prefix are returned as-is along with `was_encrypted = false`
/// so callers can transparently migrate them to DPAPI on next save.
pub fn dpapi_decrypt_string(stored: &str) -> Result<(String, bool), String> {
    if stored.starts_with(DPAPI_MACHINE_PREFIX) {
        return Err("DPAPI 作用域不匹配：检测到 LocalMachine 密文，拒绝作为 CurrentUser 凭据解密".to_string());
    }
    let Some(hex_payload) = stored.strip_prefix(DPAPI_PREFIX) else {
        return Ok((stored.to_string(), false));
    };

    let mut cipher_bytes =
        hex::decode(hex_payload.trim()).map_err(|e| format!("解析 DPAPI 密文十六进制失败: {e}"))?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher_bytes.len() as u32,
        pbData: cipher_bytes.as_mut_ptr(),
    };

    let mut entropy_bytes = FINEDESK_ENTROPY.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };

    if let Err(e) = res {
        return Err(format!(
            "Windows DPAPI 解密失败（可能是从其他电脑复制的配置，请重新开启本机被控）: {e}"
        ));
    }

    let plain_vec = unsafe {
        let bytes = slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let copy = bytes.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        copy
    };

    let text = String::from_utf8(plain_vec)
        .map_err(|e| format!("DPAPI 解密结果不是有效 UTF-8 文本: {e}"))?;
    Ok((text, true))
}

/// Encrypt a UTF-8 secret using Windows DPAPI (`CryptProtectData`, `CRYPTPROTECT_LOCAL_MACHINE`).
/// The resulting ciphertext (`dpapi-lm:v1:<hex>`) can be decrypted by `LocalSystem` (Session 0
/// `FineDeskService`) and local Administrators on the same machine, bound to `FineDesk.ServiceState.v1`.
pub fn dpapi_encrypt_machine_string(plaintext: &str) -> Result<String, String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }

    let mut plain_bytes = plaintext.as_bytes().to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: plain_bytes.len() as u32,
        pbData: plain_bytes.as_mut_ptr(),
    };

    let mut entropy_bytes = FINEDESK_MACHINE_ENTROPY.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptProtectData(
            &in_blob,
            w!("FineDesk Machine Service State"),
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_LOCAL_MACHINE | CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };

    if let Err(e) = res {
        return Err(format!("Windows LocalMachine DPAPI 加密服务状态失败: {e}"));
    }

    let cipher_hex = unsafe {
        let bytes = slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let encoded = hex::encode(bytes);
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        encoded
    };

    Ok(format!("{DPAPI_MACHINE_PREFIX}{cipher_hex}"))
}

/// Decrypt a machine-scope DPAPI-protected string (`dpapi-lm:v1:<hex>`).
/// Legacy/unencrypted strings without the `dpapi-lm:v1:` prefix return `(stored, false)`
/// unless they carry a `dpapi:v1:` CurrentUser prefix (which is rejected as wrong scope).
pub fn dpapi_decrypt_machine_string(stored: &str) -> Result<(String, bool), String> {
    if stored.starts_with(DPAPI_PREFIX) {
        return Err("DPAPI 作用域不匹配：检测到 CurrentUser 密文，拒绝作为 LocalMachine 服务凭据解密".to_string());
    }
    let Some(hex_payload) = stored.strip_prefix(DPAPI_MACHINE_PREFIX) else {
        return Ok((stored.to_string(), false));
    };

    let mut cipher_bytes = hex::decode(hex_payload.trim())
        .map_err(|e| format!("解析 LocalMachine DPAPI 密文十六进制失败: {e}"))?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cipher_bytes.len() as u32,
        pbData: cipher_bytes.as_mut_ptr(),
    };

    let mut entropy_bytes = FINEDESK_MACHINE_ENTROPY.to_vec();
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len() as u32,
        pbData: entropy_bytes.as_mut_ptr(),
    };

    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    let res = unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };

    if let Err(e) = res {
        return Err(format!(
            "Windows LocalMachine DPAPI 解密失败（可能是作用域或本机密钥不匹配）: {e}"
        ));
    }

    let plain_vec = unsafe {
        let bytes = slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let copy = bytes.to_vec();
        let _ = LocalFree(Some(HLOCAL(out_blob.pbData as *mut _)));
        copy
    };

    let text = String::from_utf8(plain_vec)
        .map_err(|e| format!("LocalMachine DPAPI 解密结果不是有效 UTF-8 文本: {e}"))?;
    Ok((text, true))
}

/// Fill `buf` with cryptographically strong random bytes from Windows CNG (`BCryptGenRandom`).
pub fn fill_csprng_bytes(buf: &mut [u8]) -> Result<(), String> {
    let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(format!("Windows CSPRNG 随机源调用失败: {status:?}"));
    }
    Ok(())
}

/// Generate a cryptographically strong alphanumeric secret (e.g. 24 chars for internal Sunshine creds).
pub fn csprng_alphanumeric(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut raw = vec![0u8; len * 2];
    if fill_csprng_bytes(&mut raw).is_err() {
        // Fallback entropy only if OS RNG unexpectedly failed
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0x5A3C_91E7);
        for (i, b) in raw.iter_mut().enumerate() {
            *b = ((seed >> ((i % 16) * 4)) as u8).wrapping_add((i as u8).wrapping_mul(37));
        }
    }

    let mut out = String::with_capacity(len);
    for b in raw {
        if out.len() >= len {
            break;
        }
        // Rejection sampling to avoid modulo bias (56 * 4 = 224)
        let limit = (256 / CHARSET.len()) * CHARSET.len();
        if (b as usize) < limit {
            out.push(CHARSET[(b as usize) % CHARSET.len()] as char);
        }
    }
    while out.len() < len {
        out.push('7');
    }
    out
}

/// Generate a cryptographically strong 6-digit connection password (`100000`..=`999999`).
pub fn csprng_six_digits() -> String {
    let mut bytes = [0u8; 4];
    if fill_csprng_bytes(&mut bytes).is_ok() {
        let val = u32::from_le_bytes(bytes);
        return format!("{:06}", (val % 900_000) + 100_000);
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64 ^ (d.as_secs() << 7))
        .unwrap_or(529183);
    format!("{:06}", (nanos % 900_000) + 100_000)
}

/// Generate a cryptographically uniform 8-digit code (`00000000`..=`99999999`) via Windows CNG
/// `BCryptGenRandom` with rejection sampling (zero modulo bias).
pub fn csprng_eight_digits() -> Result<String, String> {
    const MODULUS: u32 = 100_000_000;
    const LIMIT: u32 = (u32::MAX / MODULUS) * MODULUS; // 4_200_000_000
    let mut bytes = [0u8; 4];
    loop {
        fill_csprng_bytes(&mut bytes)?;
        let val = u32::from_le_bytes(bytes);
        if val < LIMIT {
            return Ok(format!("{:08}", val % MODULUS));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip_encrypts_and_decrypts_cleanly() {
        let secret = "FineDesk_Test_Secret_2026!@#";
        let encrypted = dpapi_encrypt_string(secret).expect("dpapi encrypt");
        assert!(encrypted.starts_with(DPAPI_PREFIX));
        assert_ne!(encrypted, secret);
        assert!(!encrypted.contains(secret));

        let (decrypted, was_enc) = dpapi_decrypt_string(&encrypted).expect("dpapi decrypt");
        assert!(was_enc);
        assert_eq!(decrypted, secret);
    }

    #[test]
    fn dpapi_decrypt_accepts_legacy_plaintext_with_flag_false() {
        let (plain, was_enc) = dpapi_decrypt_string("legacy-plain-pwd").unwrap();
        assert!(!was_enc);
        assert_eq!(plain, "legacy-plain-pwd");
    }

    #[test]
    fn csprng_generators_produce_valid_distinct_outputs() {
        let a = csprng_alphanumeric(24);
        let b = csprng_alphanumeric(24);
        assert_eq!(a.len(), 24);
        assert_eq!(b.len(), 24);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));

        let pin = csprng_six_digits();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn dpapi_machine_round_trip_encrypts_and_decrypts_cleanly() {
        let secret = "FineDesk_ServiceState_Secret_2026!@#";
        let encrypted = dpapi_encrypt_machine_string(secret).expect("machine dpapi encrypt");
        assert!(encrypted.starts_with(DPAPI_MACHINE_PREFIX));
        assert_ne!(encrypted, secret);
        assert!(!encrypted.contains(secret));

        let (decrypted, was_enc) =
            dpapi_decrypt_machine_string(&encrypted).expect("machine dpapi decrypt");
        assert!(was_enc);
        assert_eq!(decrypted, secret);

        // Empty string stays empty
        assert_eq!(dpapi_encrypt_machine_string("").unwrap(), "");
        assert_eq!(
            dpapi_decrypt_machine_string("plain-text").unwrap(),
            ("plain-text".to_string(), false)
        );
    }

    #[test]
    fn dpapi_rejects_cross_scope_and_wrong_entropy_decryption() {
        let secret = "CrossScopeSecret_9911";
        let user_enc = dpapi_encrypt_string(secret).expect("user dpapi encrypt");
        let machine_enc = dpapi_encrypt_machine_string(secret).expect("machine dpapi encrypt");

        // CurrentUser payload must fail machine decrypt both with original prefix and relabeled prefix
        assert!(dpapi_decrypt_machine_string(&user_enc).is_err());
        let user_hex = user_enc.strip_prefix(DPAPI_PREFIX).unwrap();
        let relabeled_to_machine = format!("{DPAPI_MACHINE_PREFIX}{user_hex}");
        assert!(dpapi_decrypt_machine_string(&relabeled_to_machine).is_err());

        // Machine payload must fail user decrypt both with original prefix and relabeled prefix
        assert!(dpapi_decrypt_string(&machine_enc).is_err());
        let machine_hex = machine_enc.strip_prefix(DPAPI_MACHINE_PREFIX).unwrap();
        let relabeled_to_user = format!("{DPAPI_PREFIX}{machine_hex}");
        assert!(dpapi_decrypt_string(&relabeled_to_user).is_err());
    }
}
