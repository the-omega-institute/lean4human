//! Naming and image requirements used by the release and scope commands.
#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (0 < bytes.len() <= 40 && bytes@[0] != 45 && bytes@[bytes.len() - 1] != 45 &&
        forall|i:int| 0 <= i < bytes.len() ==> ({
            let b = #[trigger] bytes@[i]; 48 <= b <= 57 || 97 <= b <= 122 || b == 45
        })),))]
pub fn dns_label(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 40 || bytes[0] == 45 || bytes[bytes.len() - 1] == 45 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant i <= bytes.len(),
        forall|j:int| 0 <= j < i ==> ({
            let b = #[trigger] bytes@[j]; 48 <= b <= 57 || 97 <= b <= 122 || b == 45
        }), decreases bytes.len() - i))]
    while i < bytes.len() {
        if !matches!(bytes[i], 48..=57 | 97..=122 | 45) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bytes.len() == 64 && forall|i:int| 0 <= i < bytes.len() ==> ({
        let b = #[trigger] bytes@[i]; 48 <= b <= 57 || 97 <= b <= 102
    })),))]
pub fn sha256_hex(bytes: &[u8]) -> bool {
    if bytes.len() != 64 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant i <= bytes.len(),
        forall|j:int| 0 <= j < i ==> ({
            let b = #[trigger] bytes@[j]; 48 <= b <= 57 || 97 <= b <= 102
        }), decreases bytes.len() - i))]
    while i < bytes.len() {
        if !matches!(bytes[i], 48..=57 | 97..=102) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (length > 36 || reserved_prefix)))]
pub fn hash_service_prefix(length: usize, reserved_prefix: bool) -> bool {
    length > 36 || reserved_prefix
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures (web ==> r == 2) && (!web ==> r == 3)))]
pub fn initial_replicas(web: bool) -> u8 {
    if web {
        2
    } else {
        3
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (dns_name && name != "admin" && name != "api" && name != "www"
        && name != "chrono-cd" && name != "nyx" && name != "nyx-api" && name != "gateway")))]
pub fn app_name(name: &str, dns_name: bool) -> bool {
    dns_name
        && !matches!(
            name,
            "admin" | "api" | "www" | "chrono-cd" | "nyx" | "nyx-api" | "gateway"
        )
}
