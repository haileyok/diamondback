//! check.sh time adds this to a copy of curve, so that a nonce can be chosen.

use crate::ecdsa::{Signature, sign_with};
use crate::group::Group;
use crate::limbs::{Limbs, from_bytes, to_bytes};
use crate::{Curve, k256, p256};

/// What `sign` does once it has a nonce. The secret key is a plain number.
#[inline(never)]
pub fn sign_with_nonce(curve: Curve, secret: &[u8; 32], digest: &[u8; 32], nonce: &[u8; 32]) -> Option<[[u8; 32]; 2]> {
    fn go<G: Group>(secret: Limbs, digest: Limbs, nonce: Limbs) -> Option<Signature> {
        sign_with::<G>(G::order().to_montgomery(secret), G::order().below(digest), nonce)
    }
    let (secret, digest, nonce) = (from_bytes(secret), from_bytes(digest), from_bytes(nonce));
    let signature = match curve {
        Curve::K256 => go::<k256::Point>(secret, digest, nonce),
        Curve::P256 => go::<p256::Point>(secret, digest, nonce),
    }?;
    Some([to_bytes(signature.r), to_bytes(signature.s)])
}
