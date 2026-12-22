//! Private datagrams between the compositor and its idle coordinator.
//! Only the resolved, bounded settings cross this socket. Both ends use the
//! same validation as the persistent profile editor.
use tessera_desktop::settings::IdleSettings;

pub const MAX_BYTES: usize = 512;

pub fn encode(policy: &IdleSettings) -> Option<Vec<u8>> {
    let bytes = serde_json::to_vec(policy).ok()?;
    (bytes.len() <= MAX_BYTES).then_some(bytes)
}

pub fn decode(bytes: &[u8]) -> Option<IdleSettings> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let policy: IdleSettings = serde_json::from_slice(bytes).ok()?;
    policy.validate().ok()?;
    Some(policy.effective(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_truncated_incomplete_oversized_and_out_of_range_updates() {
        let policy = IdleSettings::default();
        let msg = encode(&policy).unwrap();
        assert_eq!(decode(&msg), Some(policy));
        assert!(decode(&msg[..msg.len() - 1]).is_none());
        assert!(decode(b"{}").is_none());
        assert!(decode(&[0; MAX_BYTES + 1]).is_none());
        assert!(
            decode(
                &encode(&IdleSettings {
                    dim_percent: 0,
                    ..policy
                })
                .unwrap()
            )
            .is_none()
        );
    }
}
