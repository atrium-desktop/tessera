//! D-Bus client for `org.atrium.Portal.ScreenCastPermissions` (ADR-0328).
//!
//! Queries and revokes persisted ScreenCast restore grants owned by
//! `xdg-desktop-portal-atrium`. Never touches raw `restore_token` secrets.

use tessera_dbus::{Connection, Value};

const PORTAL_BUS: &str = "org.freedesktop.impl.portal.desktop.atrium";
const PERMISSIONS_PATH: &str = "/org/atrium/Portal/ScreenCastPermissions";
const PERMISSIONS_IFACE: &str = "org.atrium.Portal.ScreenCastPermissions";

/// One persisted (mode-2) ScreenCast grant reported by the portal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScreenCastGrant {
    pub grant_id: String,
    pub app_id: String,
    pub source_type: String,
    pub target_label: String,
    pub created_at: u64,
    pub last_used_at: u64,
    pub active_sessions: u32,
}

/// Pluggable backend for [`crate::modules::PrivacyModule`] so tests can
/// exercise listing and revocation without a live D-Bus session.
pub(crate) trait PrivacyBackend {
    fn list(&mut self) -> Result<Vec<ScreenCastGrant>, ()>;
    fn revoke(&mut self, grant_id: &str) -> Result<bool, ()>;
    fn revoke_all(&mut self) -> Result<u32, ()>;
}

/// Production backend talking to `xdg-desktop-portal-atrium` over the user's
/// session D-Bus, reusing one connection across queries and revocations.
#[derive(Default)]
pub(crate) struct PortalPrivacyBackend {
    bus: Option<Connection>,
}

impl PortalPrivacyBackend {
    fn call<A: tessera_dbus::ToArgs>(
        &mut self,
        member: &str,
        args: &A,
    ) -> Result<tessera_dbus::Message, ()> {
        for attempt in 0..2 {
            let bus = match self.bus.as_ref() {
                Some(existing) => existing,
                None => {
                    let conn = Connection::session().map_err(|_| ())?;
                    self.bus.insert(conn)
                }
            };
            match bus.call_method(
                Some(PORTAL_BUS),
                PERMISSIONS_PATH,
                Some(PERMISSIONS_IFACE),
                member,
                args,
            ) {
                Ok(reply) => return Ok(reply),
                Err(tessera_dbus::Error::Disconnected) if attempt == 0 => {
                    self.bus = None;
                }
                Err(_) => return Err(()),
            }
        }
        Err(())
    }
}

impl PrivacyBackend for PortalPrivacyBackend {
    fn list(&mut self) -> Result<Vec<ScreenCastGrant>, ()> {
        let reply = self.call("List", &())?;
        decode_list(&reply.body)
    }

    fn revoke(&mut self, grant_id: &str) -> Result<bool, ()> {
        let reply = self.call("Revoke", &(grant_id,))?;
        match reply.body.as_slice() {
            [Value::Bool(ok)] => Ok(*ok),
            _ => Err(()),
        }
    }

    fn revoke_all(&mut self) -> Result<u32, ()> {
        let reply = self.call("RevokeAll", &())?;
        match reply.body.as_slice() {
            [Value::Uint32(count)] => Ok(*count),
            _ => Err(()),
        }
    }
}

fn decode_list(body: &[Value]) -> Result<Vec<ScreenCastGrant>, ()> {
    let [Value::Array(_, items)] = body else {
        return Err(());
    };
    let mut grants = Vec::with_capacity(items.len());
    for item in items {
        let Value::Struct(fields) = item else {
            return Err(());
        };
        let [
            Value::String(grant_id),
            Value::String(app_id),
            Value::String(source_type),
            Value::String(target_label),
            Value::Uint64(created_at),
            Value::Uint64(last_used_at),
            Value::Uint32(active_sessions),
        ] = fields.as_slice()
        else {
            return Err(());
        };
        grants.push(ScreenCastGrant {
            grant_id: grant_id.clone(),
            app_id: app_id.clone(),
            source_type: source_type.clone(),
            target_label: target_label.clone(),
            created_at: *created_at,
            last_used_at: *last_used_at,
            active_sessions: *active_sessions,
        });
    }
    Ok(grants)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_list_parses_permission_tuples() {
        let body = vec![Value::Array(
            "(ssssttu)".into(),
            vec![Value::Struct(vec![
                Value::String("grant-1".into()),
                Value::String("com.obsproject.Studio".into()),
                Value::String("workspace".into()),
                Value::String("DP-1 · Stream".into()),
                Value::Uint64(1700000000),
                Value::Uint64(1700000100),
                Value::Uint32(1),
            ])],
        )];
        let grants = decode_list(&body).expect("decoded");
        assert_eq!(
            grants,
            vec![ScreenCastGrant {
                grant_id: "grant-1".into(),
                app_id: "com.obsproject.Studio".into(),
                source_type: "workspace".into(),
                target_label: "DP-1 · Stream".into(),
                created_at: 1700000000,
                last_used_at: 1700000100,
                active_sessions: 1,
            }]
        );
    }
}
