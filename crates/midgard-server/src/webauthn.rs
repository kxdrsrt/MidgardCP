//! WebAuthn relying party for passkeys (docs/04-security.md, "Passkeys"): the checks of the W3C spec, §7.1
//! (registration) and §7.2 (authentication), for what MidgardCP asks for – discoverable credentials with user
//! verification and attestation `none`. Attestation statements are not checked (passkeys are synced between devices;
//! the spec's "none" conveyance). Signatures go through `ring`: ES256 (P-256), EdDSA (Ed25519), RS256 (RSA ≥ 2048).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ED25519, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents,
    UnparsedPublicKey,
};

pub const ES256: i64 = -7;
pub const EDDSA: i64 = -8;
pub const RS256: i64 = -257;

const UP: u8 = 0x01;
const UV: u8 = 0x04;
const BE: u8 = 0x08;
const BS: u8 = 0x10;
const AT: u8 = 0x40;
const ED: u8 = 0x80;

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn unb64(s: &str) -> Result<Vec<u8>, &'static str> {
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| "passkey_invalid")
}

/// Who we are to the browser: the RP ID (the site's host) and the exact origin the browser must report.
#[derive(Debug, Clone)]
pub struct Rp {
    pub id: String,
    pub origin: String,
}

impl Rp {
    /// From `server.public_url`. `None` where browsers refuse passkeys: no URL, an IP address as host (an RP ID must
    /// be a domain), or plain http anywhere but `localhost`.
    pub fn from_public_url(url: &str) -> Option<Rp> {
        let (scheme, rest) = url.trim_end_matches('/').split_once("://")?;
        let authority = rest.split(['/', '?', '#']).next()?;
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, port)) if !h.ends_with(']') && port.bytes().all(|b| b.is_ascii_digit()) => {
                (h, Some(port))
            }
            _ => (authority, None),
        };
        let host = host.to_ascii_lowercase();
        let ip = host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok();
        let secure = scheme == "https"
            || (scheme == "http" && (host == "localhost" || host.ends_with(".localhost")));
        if ip || !secure || !host.contains(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
        // Browsers leave the scheme's default port out of the origin they report.
        let origin = match port {
            Some(p) if !(scheme == "https" && p == "443") && !(scheme == "http" && p == "80") => {
                format!("{scheme}://{host}:{p}")
            }
            _ => format!("{scheme}://{host}"),
        };
        Some(Rp { id: host, origin })
    }
}

// ---------- CBOR (RFC 8949), only what WebAuthn sends: definite lengths, no tags ----------

#[derive(Debug, Clone, PartialEq)]
pub enum Cbor {
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Simple(u8),
    Float,
}

impl Cbor {
    fn get(&self, key: &Cbor) -> Option<&Cbor> {
        match self {
            Cbor::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn int(&self, key: i128) -> Option<i128> {
        match self.get(&Cbor::Int(key))? {
            Cbor::Int(i) => Some(*i),
            _ => None,
        }
    }
    fn bytes(&self, key: i128) -> Option<&[u8]> {
        match self.get(&Cbor::Int(key))? {
            Cbor::Bytes(b) => Some(b),
            _ => None,
        }
    }
}

/// One CBOR item at the start of `buf`: the value and how many bytes it took.
pub fn cbor(buf: &[u8]) -> Result<(Cbor, usize), &'static str> {
    let mut pos = 0;
    let v = item(buf, &mut pos, 0)?;
    Ok((v, pos))
}

fn item(buf: &[u8], pos: &mut usize, depth: u8) -> Result<Cbor, &'static str> {
    const BAD: &str = "passkey_invalid";
    if depth > 8 {
        return Err(BAD);
    }
    let first = *buf.get(*pos).ok_or(BAD)?;
    *pos += 1;
    let (major, info) = (first >> 5, first & 0x1f);
    let arg = |pos: &mut usize| -> Result<u64, &'static str> {
        let n = match info {
            0..=23 => return Ok(u64::from(info)),
            24 => 1,
            25 => 2,
            26 => 4,
            27 => 8,
            _ => return Err(BAD),
        };
        let bytes = buf.get(*pos..*pos + n).ok_or(BAD)?;
        *pos += n;
        Ok(bytes.iter().fold(0u64, |a, b| (a << 8) | u64::from(*b)))
    };
    let take = |pos: &mut usize, n: u64| -> Result<Vec<u8>, &'static str> {
        let n = usize::try_from(n).map_err(|_| BAD)?;
        let end = pos.checked_add(n).ok_or(BAD)?;
        let v = buf.get(*pos..end).ok_or(BAD)?.to_vec();
        *pos = end;
        Ok(v)
    };
    Ok(match major {
        0 => Cbor::Int(i128::from(arg(pos)?)),
        1 => Cbor::Int(-1 - i128::from(arg(pos)?)),
        2 => {
            let n = arg(pos)?;
            Cbor::Bytes(take(pos, n)?)
        }
        3 => {
            let n = arg(pos)?;
            Cbor::Text(String::from_utf8(take(pos, n)?).map_err(|_| BAD)?)
        }
        4 => {
            let n = arg(pos)?;
            if n > 64 {
                return Err(BAD);
            }
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                v.push(item(buf, pos, depth + 1)?);
            }
            Cbor::Array(v)
        }
        5 => {
            let n = arg(pos)?;
            if n > 64 {
                return Err(BAD);
            }
            let mut v = Vec::with_capacity(n as usize);
            for _ in 0..n {
                let k = item(buf, pos, depth + 1)?;
                let val = item(buf, pos, depth + 1)?;
                v.push((k, val));
            }
            Cbor::Map(v)
        }
        7 => match info {
            0..=23 => Cbor::Simple(info),
            24 => Cbor::Simple(*take(pos, 1)?.first().ok_or(BAD)?),
            25..=27 => {
                take(pos, 1 << (info - 24))?;
                Cbor::Float
            }
            _ => return Err(BAD),
        },
        _ => return Err(BAD),
    })
}

// ---------- keys ----------

/// A credential public key as COSE_Key (RFC 9053), reduced to what verification needs.
#[derive(Debug, Clone, PartialEq)]
pub enum PublicKey {
    /// Uncompressed SEC1 point `04 || x || y`.
    Es256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rs256 {
        n: Vec<u8>,
        e: Vec<u8>,
    },
}

impl PublicKey {
    pub fn from_cose(cose: &[u8]) -> Result<(PublicKey, i64), &'static str> {
        const BAD: &str = "passkey_algorithm";
        let (key, used) = cbor(cose).map_err(|_| "passkey_invalid")?;
        if used != cose.len() {
            return Err("passkey_invalid");
        }
        let alg = key.int(3).ok_or(BAD)?;
        let kty = key.int(1).ok_or(BAD)?;
        let k = match (alg, kty) {
            (-7, 2) => {
                let (x, y) = (key.bytes(-2).ok_or(BAD)?, key.bytes(-3).ok_or(BAD)?);
                if key.int(-1) != Some(1) || x.len() != 32 || y.len() != 32 {
                    return Err(BAD);
                }
                let mut p = vec![4u8];
                p.extend_from_slice(x);
                p.extend_from_slice(y);
                PublicKey::Es256(p)
            }
            (-8, 1) => {
                let x = key.bytes(-2).ok_or(BAD)?;
                if key.int(-1) != Some(6) || x.len() != 32 {
                    return Err(BAD);
                }
                PublicKey::Ed25519(x.to_vec())
            }
            (-257, 3) => {
                let (n, e) = (key.bytes(-1).ok_or(BAD)?, key.bytes(-2).ok_or(BAD)?);
                if n.len() < 256 || n.len() > 1024 || e.is_empty() || e.len() > 8 {
                    return Err(BAD);
                }
                PublicKey::Rs256 {
                    n: n.to_vec(),
                    e: e.to_vec(),
                }
            }
            _ => return Err(BAD),
        };
        Ok((k, alg as i64))
    }

    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> bool {
        match self {
            PublicKey::Es256(p) => UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, p)
                .verify(msg, sig)
                .is_ok(),
            PublicKey::Ed25519(x) => UnparsedPublicKey::new(&ED25519, x).verify(msg, sig).is_ok(),
            PublicKey::Rs256 { n, e } => RsaPublicKeyComponents { n, e }
                .verify(&RSA_PKCS1_2048_8192_SHA256, msg, sig)
                .is_ok(),
        }
    }
}

// ---------- authenticator data and client data ----------

#[derive(Debug)]
struct AuthData {
    rp_id_hash: [u8; 32],
    flags: u8,
    sign_count: u32,
    /// AAGUID, credential id, COSE public key.
    attested: Option<([u8; 16], Vec<u8>, Vec<u8>)>,
}

fn auth_data(buf: &[u8]) -> Result<AuthData, &'static str> {
    const BAD: &str = "passkey_invalid";
    if buf.len() < 37 {
        return Err(BAD);
    }
    let rp_id_hash: [u8; 32] = buf[..32].try_into().map_err(|_| BAD)?;
    let flags = buf[32];
    let sign_count = u32::from_be_bytes(buf[33..37].try_into().map_err(|_| BAD)?);
    let mut pos = 37;
    let attested = if flags & AT != 0 {
        let aaguid: [u8; 16] = buf
            .get(pos..pos + 16)
            .ok_or(BAD)?
            .try_into()
            .map_err(|_| BAD)?;
        pos += 16;
        let len = usize::from(u16::from_be_bytes(
            buf.get(pos..pos + 2)
                .ok_or(BAD)?
                .try_into()
                .map_err(|_| BAD)?,
        ));
        pos += 2;
        if !(16..=1023).contains(&len) {
            return Err(BAD);
        }
        let id = buf.get(pos..pos + len).ok_or(BAD)?.to_vec();
        pos += len;
        let (_, used) = cbor(&buf[pos..])?;
        let key = buf[pos..pos + used].to_vec();
        pos += used;
        Some((aaguid, id, key))
    } else {
        None
    };
    if flags & ED != 0 {
        let (_, used) = cbor(&buf[pos..])?;
        pos += used;
    }
    if pos != buf.len() || (flags & BS != 0 && flags & BE == 0) {
        return Err(BAD);
    }
    Ok(AuthData {
        rp_id_hash,
        flags,
        sign_count,
        attested,
    })
}

/// `clientDataJSON` as the browser wrote it: type, our challenge, our origin, not from a frame of another site.
fn client_data(rp: &Rp, json: &[u8], kind: &str, challenge: &[u8]) -> Result<(), &'static str> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|_| "passkey_invalid")?;
    if v["type"] != kind {
        return Err("passkey_invalid");
    }
    let sent = v["challenge"].as_str().map(unb64).transpose()?;
    if sent.as_deref() != Some(challenge) {
        return Err("passkey_challenge");
    }
    if v["origin"] != rp.origin.as_str() || v["crossOrigin"] == true || !v["topOrigin"].is_null() {
        return Err("passkey_origin");
    }
    Ok(())
}

fn rp_and_user(rp: &Rp, a: &AuthData) -> Result<(), &'static str> {
    if a.rp_id_hash != digest(&SHA256, rp.id.as_bytes()).as_ref() {
        return Err("passkey_origin");
    }
    if a.flags & UP == 0 || a.flags & UV == 0 {
        return Err("passkey_user_verification");
    }
    Ok(())
}

/// A credential that registration accepted.
#[derive(Debug)]
pub struct NewCredential {
    pub id: Vec<u8>,
    /// COSE_Key, stored as sent.
    pub public_key: Vec<u8>,
    pub alg: i64,
    pub sign_count: u32,
    pub aaguid: [u8; 16],
    pub backup_eligible: bool,
    pub backed_up: bool,
}

/// §7.1: `navigator.credentials.create()`'s response for `challenge`.
pub fn register(
    rp: &Rp,
    challenge: &[u8],
    client_data_json: &[u8],
    attestation_object: &[u8],
) -> Result<NewCredential, &'static str> {
    client_data(rp, client_data_json, "webauthn.create", challenge)?;
    let (att, used) = cbor(attestation_object)?;
    if used != attestation_object.len() {
        return Err("passkey_invalid");
    }
    let Some(Cbor::Bytes(raw)) = att.get(&Cbor::Text("authData".into())) else {
        return Err("passkey_invalid");
    };
    let a = auth_data(raw)?;
    rp_and_user(rp, &a)?;
    let (aaguid, id, key) = a.attested.ok_or("passkey_invalid")?;
    let (_, alg) = PublicKey::from_cose(&key)?;
    Ok(NewCredential {
        id,
        public_key: key,
        alg,
        sign_count: a.sign_count,
        aaguid,
        backup_eligible: a.flags & BE != 0,
        backed_up: a.flags & BS != 0,
    })
}

/// What a successful sign-in reports about the credential.
#[derive(Debug, PartialEq)]
pub struct Assertion {
    pub sign_count: u32,
    pub backed_up: bool,
}

/// §7.2: `navigator.credentials.get()`'s response for `challenge`, against the stored COSE key. The signature
/// counter is checked by the caller against the stored one, in the same database update.
pub fn authenticate(
    rp: &Rp,
    challenge: &[u8],
    client_data_json: &[u8],
    authenticator_data: &[u8],
    signature: &[u8],
    cose_key: &[u8],
) -> Result<Assertion, &'static str> {
    client_data(rp, client_data_json, "webauthn.get", challenge)?;
    let a = auth_data(authenticator_data)?;
    if a.attested.is_some() {
        return Err("passkey_invalid");
    }
    rp_and_user(rp, &a)?;
    let (key, _) = PublicKey::from_cose(cose_key)?;
    let mut msg = authenticator_data.to_vec();
    msg.extend_from_slice(digest(&SHA256, client_data_json).as_ref());
    if !key.verify(&msg, signature) {
        return Err("passkey_signature");
    }
    Ok(Assertion {
        sign_count: a.sign_count,
        backed_up: a.flags & BS != 0,
    })
}

/// A software authenticator for tests: real keys and signatures, the bytes a browser would send.
#[cfg(test)]
pub mod soft {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

    pub enum Key {
        P256(EcdsaKeyPair),
        Ed(Ed25519KeyPair),
    }

    pub struct Authenticator {
        pub key: Key,
        pub id: Vec<u8>,
        pub counter: u32,
        pub flags: u8,
    }

    fn cbor_head(major: u8, n: u64, out: &mut Vec<u8>) {
        let m = major << 5;
        match n {
            0..=23 => out.push(m | n as u8),
            24..=0xff => out.extend([m | 24, n as u8]),
            0x100..=0xffff => {
                out.push(m | 25);
                out.extend((n as u16).to_be_bytes());
            }
            _ => {
                out.push(m | 26);
                out.extend((n as u32).to_be_bytes());
            }
        }
    }
    fn int(i: i64, out: &mut Vec<u8>) {
        if i >= 0 {
            cbor_head(0, i as u64, out)
        } else {
            cbor_head(1, (-1 - i) as u64, out)
        }
    }
    fn bytes(b: &[u8], out: &mut Vec<u8>) {
        cbor_head(2, b.len() as u64, out);
        out.extend_from_slice(b);
    }
    fn text(t: &str, out: &mut Vec<u8>) {
        cbor_head(3, t.len() as u64, out);
        out.extend_from_slice(t.as_bytes());
    }

    impl Authenticator {
        pub fn p256() -> Self {
            let rng = SystemRandom::new();
            let pkcs8 =
                EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
            let key =
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
                    .unwrap();
            Self {
                key: Key::P256(key),
                id: (0..32).map(|_| rand::random::<u8>()).collect(),
                counter: 0,
                flags: UP | UV | BE | BS,
            }
        }
        pub fn ed25519() -> Self {
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            Self {
                key: Key::Ed(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()),
                ..Self::p256()
            }
        }
        pub fn cose(&self) -> Vec<u8> {
            let mut out = Vec::new();
            match &self.key {
                Key::P256(k) => {
                    let p = k.public_key().as_ref();
                    cbor_head(5, 5, &mut out);
                    int(1, &mut out);
                    int(2, &mut out);
                    int(3, &mut out);
                    int(-7, &mut out);
                    int(-1, &mut out);
                    int(1, &mut out);
                    int(-2, &mut out);
                    bytes(&p[1..33], &mut out);
                    int(-3, &mut out);
                    bytes(&p[33..65], &mut out);
                }
                Key::Ed(k) => {
                    cbor_head(5, 4, &mut out);
                    int(1, &mut out);
                    int(1, &mut out);
                    int(3, &mut out);
                    int(-8, &mut out);
                    int(-1, &mut out);
                    int(6, &mut out);
                    int(-2, &mut out);
                    bytes(k.public_key().as_ref(), &mut out);
                }
            }
            out
        }
        pub fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
            serde_json::json!({ "type": kind, "challenge": b64(challenge), "origin": origin, "crossOrigin": false })
                .to_string()
                .into_bytes()
        }
        fn auth_data(&self, rp_id: &str, attested: bool) -> Vec<u8> {
            let mut a = digest(&SHA256, rp_id.as_bytes()).as_ref().to_vec();
            a.push(self.flags | if attested { AT } else { 0 });
            a.extend(self.counter.to_be_bytes());
            if attested {
                a.extend([0u8; 16]);
                a.extend((self.id.len() as u16).to_be_bytes());
                a.extend(&self.id);
                a.extend(self.cose());
            }
            a
        }
        /// `(clientDataJSON, attestationObject)` for registration.
        pub fn create(&self, rp_id: &str, origin: &str, challenge: &[u8]) -> (Vec<u8>, Vec<u8>) {
            let mut att = Vec::new();
            cbor_head(5, 3, &mut att);
            text("fmt", &mut att);
            text("none", &mut att);
            text("attStmt", &mut att);
            cbor_head(5, 0, &mut att);
            text("authData", &mut att);
            bytes(&self.auth_data(rp_id, true), &mut att);
            (Self::client_data("webauthn.create", challenge, origin), att)
        }
        /// `(clientDataJSON, authenticatorData, signature)` for a sign-in; counts up first.
        pub fn get(
            &mut self,
            rp_id: &str,
            origin: &str,
            challenge: &[u8],
        ) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            if self.counter > 0 {
                self.counter += 1;
            }
            let cd = Self::client_data("webauthn.get", challenge, origin);
            let ad = self.auth_data(rp_id, false);
            let sig = self.sign(&ad, &cd);
            (cd, ad, sig)
        }
        pub fn sign(&self, ad: &[u8], cd: &[u8]) -> Vec<u8> {
            let mut msg = ad.to_vec();
            msg.extend_from_slice(digest(&SHA256, cd).as_ref());
            match &self.key {
                Key::P256(k) => k
                    .sign(&SystemRandom::new(), &msg)
                    .unwrap()
                    .as_ref()
                    .to_vec(),
                Key::Ed(k) => k.sign(&msg).as_ref().to_vec(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::soft::Authenticator;
    use super::*;

    fn rp() -> Rp {
        Rp::from_public_url("https://cp.example.org").unwrap()
    }

    #[test]
    fn rp_from_the_public_url() {
        let r = Rp::from_public_url("https://CP.Example.org:8443/").unwrap();
        assert_eq!(
            (r.id.as_str(), r.origin.as_str()),
            ("cp.example.org", "https://cp.example.org:8443")
        );
        let d = Rp::from_public_url("https://cp.example.org:443").unwrap();
        assert_eq!(
            d.origin, "https://cp.example.org",
            "default port as the browser reports it"
        );
        let l = Rp::from_public_url("http://localhost:8080").unwrap();
        assert_eq!(
            (l.id.as_str(), l.origin.as_str()),
            ("localhost", "http://localhost:8080")
        );
        for no in [
            "http://cp.example.org",
            "https://127.0.0.1",
            "http://127.0.0.1:8080",
            "https://[::1]:8080",
            "cp",
            "",
        ] {
            assert!(Rp::from_public_url(no).is_none(), "{no}");
        }
    }

    #[test]
    fn register_then_sign_in_with_p256_and_ed25519() {
        for mut a in [Authenticator::p256(), Authenticator::ed25519()] {
            let challenge = [7u8; 32];
            let (cd, att) = a.create("cp.example.org", "https://cp.example.org", &challenge);
            let c = register(&rp(), &challenge, &cd, &att).unwrap();
            assert_eq!(c.id, a.id);
            assert!(c.backup_eligible && c.backed_up);
            assert!([ES256, EDDSA].contains(&c.alg));
            let (cd, ad, sig) = a.get("cp.example.org", "https://cp.example.org", &[9; 32]);
            let got = authenticate(&rp(), &[9; 32], &cd, &ad, &sig, &c.public_key).unwrap();
            assert_eq!(
                got,
                Assertion {
                    sign_count: 0,
                    backed_up: true
                }
            );
        }
    }

    #[test]
    fn every_check_refuses_on_its_own() {
        let mut a = Authenticator::p256();
        let ch = [1u8; 32];
        let (cd, att) = a.create("cp.example.org", "https://cp.example.org", &ch);
        let key = register(&rp(), &ch, &cd, &att).unwrap().public_key;
        let ok = |cd: &[u8], ad: &[u8], sig: &[u8]| authenticate(&rp(), &ch, cd, ad, sig, &key);

        let (cd, ad, sig) = a.get("cp.example.org", "https://cp.example.org", &ch);
        assert!(ok(&cd, &ad, &sig).is_ok());
        // Another challenge, origin, site (RP ID) or the registration type.
        let (cd2, ad2, sig2) = a.get("cp.example.org", "https://cp.example.org", &[2; 32]);
        assert_eq!(ok(&cd2, &ad2, &sig2), Err("passkey_challenge"));
        let (cd2, ad2, sig2) = a.get("cp.example.org", "https://evil.example", &ch);
        assert_eq!(ok(&cd2, &ad2, &sig2), Err("passkey_origin"));
        let (cd2, ad2, sig2) = a.get("evil.example", "https://cp.example.org", &ch);
        assert_eq!(ok(&cd2, &ad2, &sig2), Err("passkey_origin"));
        let cd2 = Authenticator::client_data("webauthn.create", &ch, "https://cp.example.org");
        let sig2 = a.sign(&ad, &cd2);
        assert_eq!(ok(&cd2, &ad, &sig2), Err("passkey_invalid"));
        // Framed by another site.
        let mut framed: serde_json::Value = serde_json::from_slice(&cd).unwrap();
        framed["crossOrigin"] = true.into();
        let framed = framed.to_string().into_bytes();
        assert_eq!(
            ok(&framed, &ad, &a.sign(&ad, &framed)),
            Err("passkey_origin")
        );
        // No user verification.
        a.flags = UP | BE;
        let (cd2, ad2, sig2) = a.get("cp.example.org", "https://cp.example.org", &ch);
        assert_eq!(ok(&cd2, &ad2, &sig2), Err("passkey_user_verification"));
        // Backed up without being eligible is malformed.
        a.flags = UP | UV | BS;
        let (cd2, ad2, sig2) = a.get("cp.example.org", "https://cp.example.org", &ch);
        assert_eq!(ok(&cd2, &ad2, &sig2), Err("passkey_invalid"));
        // A changed byte breaks the signature; another key does not fit.
        let mut ad3 = ad.clone();
        ad3[34] ^= 1;
        assert_eq!(ok(&cd, &ad3, &sig), Err("passkey_signature"));
        let other = Authenticator::p256();
        assert_eq!(
            ok(&cd, &ad, &other.sign(&ad, &cd)),
            Err("passkey_signature")
        );
    }

    #[test]
    fn malformed_input_is_an_error_not_a_panic() {
        for bad in [
            &[][..],
            &[0xa1],
            &[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
            &[0x9f],
            &[0xff],
        ] {
            assert!(cbor(bad).is_err(), "{bad:?}");
        }
        let deep = vec![0x81u8; 40];
        assert!(cbor(&deep).is_err(), "nesting is limited");
        let rp = rp();
        assert!(register(&rp, &[0; 32], b"{}", &[0xa0]).is_err());
        assert!(authenticate(&rp, &[0; 32], b"not json", &[0; 37], &[], &[]).is_err());
        // Unknown algorithms and wrong key sizes.
        assert_eq!(
            PublicKey::from_cose(&[0xa2, 0x01, 0x02, 0x03, 0x26]).unwrap_err(),
            "passkey_algorithm"
        );
        assert_eq!(
            PublicKey::from_cose(&[0xa2, 0x01, 0x01, 0x03, 0x38, 0x22]).unwrap_err(),
            "passkey_algorithm"
        );
    }
}
