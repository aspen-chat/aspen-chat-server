//! What an identity provider's record assumes of a create request that leaves a choice out.

/// Whether a provider added without saying offers sign-in at once: it does, since one added
/// to be tried later is added with `enabled: false`.
pub fn enabled_by_default() -> bool {
    true
}
