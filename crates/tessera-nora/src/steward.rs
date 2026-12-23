//! Nora desktop steward execution engine and risk gate (ADR-0341).

use std::io;

use serde_json::Value;
use tessera_ipc::Client;
use tessera_protocol::{ConfirmPickResult, DesktopContextSnapshot, EntryDescriptor, EntryRisk};

use crate::planner::{NoraProvider, PlanOutcome};
use crate::policy::{NoraPolicy, PolicyDecision};

/// Outcome of one planned entry step.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Executed,
    DeniedByPolicy,
    DeniedByUser,
    Failed,
}

/// Auditable execution record for one planned step.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StepExecution {
    pub entry_id: String,
    pub risk: EntryRisk,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Complete report returned by [`Steward::handle`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StewardReport {
    pub provider: String,
    pub reply: String,
    pub executions: Vec<StepExecution>,
}

/// Confirmation gate invoked before executing `Disruptive` or `Sensitive`
/// desktop entries (`[INV-NORA-02]`).
pub trait ConfirmationHandler<B: DesktopBackend + ?Sized = IpcBackend> {
    fn confirm(
        &mut self,
        backend: &mut B,
        entry: &EntryDescriptor,
        params: &Value,
        rationale: &str,
    ) -> Result<bool, String>;
}

/// Transport abstraction so [`Steward`] works against both live `tessera-ipc`
/// sessions and deterministic in-memory test doubles.
pub trait DesktopBackend {
    fn list_entries(&mut self) -> io::Result<Vec<EntryDescriptor>>;
    fn get_desktop_context(&mut self) -> io::Result<DesktopContextSnapshot>;
    fn invoke_entry(&mut self, id: &str, params: Value) -> io::Result<(String, EntryRisk, Value)>;
    /// Ask the compositor's trusted modal UI to confirm a disruptive/sensitive
    /// entry. Returns `None` when the backend does not support compositor UI
    /// confirmation.
    fn pick_confirm(
        &mut self,
        _title: String,
        _body: String,
        _accept_label: Option<String>,
    ) -> Option<io::Result<ConfirmPickResult>> {
        None
    }
}

/// Live `tessera-ipc` backend for Nora.
pub struct IpcBackend {
    client: Client,
}

impl IpcBackend {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    pub fn client_mut(&mut self) -> &mut Client {
        &mut self.client
    }
}

impl DesktopBackend for IpcBackend {
    fn list_entries(&mut self) -> io::Result<Vec<EntryDescriptor>> {
        self.client.list_entries()
    }

    fn get_desktop_context(&mut self) -> io::Result<DesktopContextSnapshot> {
        self.client.get_desktop_context()
    }

    fn invoke_entry(&mut self, id: &str, params: Value) -> io::Result<(String, EntryRisk, Value)> {
        self.client.invoke_entry(id, params, None)
    }

    fn pick_confirm(
        &mut self,
        title: String,
        body: String,
        accept_label: Option<String>,
    ) -> Option<io::Result<ConfirmPickResult>> {
        Some(self.client.pick_confirm(title, body, accept_label))
    }
}

/// Nora steward orchestrating context discovery, planning, risk gating, and
/// unified entry execution.
pub struct Steward<B, P, C> {
    backend: B,
    provider: P,
    confirm: C,
    policy: NoraPolicy,
}

impl<B, P, C> Steward<B, P, C>
where
    B: DesktopBackend,
    P: NoraProvider,
    C: ConfirmationHandler<B>,
{
    pub fn new(backend: B, provider: P, confirm: C) -> Self {
        Self::with_policy(backend, provider, confirm, NoraPolicy::default())
    }

    pub fn with_policy(backend: B, provider: P, confirm: C, policy: NoraPolicy) -> Self {
        Self {
            backend,
            provider,
            confirm,
            policy,
        }
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    /// Process one natural-language request against the live desktop.
    pub fn handle(&mut self, prompt: &str) -> Result<StewardReport, String> {
        let entries = self
            .backend
            .list_entries()
            .map_err(|e| format!("failed to list desktop entries: {e}"))?;
        let context = self
            .backend
            .get_desktop_context()
            .map_err(|e| format!("failed to read desktop context: {e}"))?;

        let outcome = self.provider.plan(prompt, &context, &entries)?;
        match outcome {
            PlanOutcome::Reply(reply) => Ok(StewardReport {
                provider: self.provider.name().to_string(),
                reply,
                executions: Vec::new(),
            }),
            PlanOutcome::Steps { reply, steps } => {
                let mut executions = Vec::with_capacity(steps.len());
                for step in steps {
                    let Some(descriptor) = entries.iter().find(|e| e.id == step.entry_id) else {
                        executions.push(StepExecution {
                            entry_id: step.entry_id.clone(),
                            risk: EntryRisk::Sensitive,
                            status: StepStatus::Failed,
                            result: None,
                            error: Some(format!(
                                "entry '{}' is not available in this session scope",
                                step.entry_id
                            )),
                        });
                        continue;
                    };

                    // [INV-NORA-02] & [INV-NORA-03]: Evaluate declarative policy + risk gate.
                    match self.policy.evaluate(descriptor) {
                        PolicyDecision::Deny => {
                            executions.push(StepExecution {
                                entry_id: descriptor.id.clone(),
                                risk: descriptor.risk,
                                status: StepStatus::DeniedByPolicy,
                                result: None,
                                error: Some("denied by Nora policy".to_string()),
                            });
                            continue;
                        }
                        PolicyDecision::Ask => {
                            match self.confirm.confirm(
                                &mut self.backend,
                                descriptor,
                                &step.params,
                                &step.rationale,
                            ) {
                                Ok(true) => {}
                                Ok(false) => {
                                    executions.push(StepExecution {
                                        entry_id: descriptor.id.clone(),
                                        risk: descriptor.risk,
                                        status: StepStatus::DeniedByUser,
                                        result: None,
                                        error: Some("confirmation declined".to_string()),
                                    });
                                    continue;
                                }
                                Err(err) => {
                                    executions.push(StepExecution {
                                        entry_id: descriptor.id.clone(),
                                        risk: descriptor.risk,
                                        status: StepStatus::DeniedByUser,
                                        result: None,
                                        error: Some(err),
                                    });
                                    continue;
                                }
                            }
                        }
                        PolicyDecision::Allow => {}
                    }

                    match self.backend.invoke_entry(&descriptor.id, step.params) {
                        Ok((invoked_id, risk, result)) => executions.push(StepExecution {
                            entry_id: invoked_id,
                            risk,
                            status: StepStatus::Executed,
                            result: Some(result),
                            error: None,
                        }),
                        Err(err) => executions.push(StepExecution {
                            entry_id: descriptor.id.clone(),
                            risk: descriptor.risk,
                            status: StepStatus::Failed,
                            result: None,
                            error: Some(err.to_string()),
                        }),
                    }
                }

                Ok(StewardReport {
                    provider: self.provider.name().to_string(),
                    reply,
                    executions,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::LocalIntentProvider;
    use serde_json::json;
    use tessera_desktop::window::WindowId;

    struct FakeBackend {
        context: DesktopContextSnapshot,
        invoked: Vec<(String, Value)>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                context: DesktopContextSnapshot {
                    focused_window_id: Some(WindowId(42)),
                    ..DesktopContextSnapshot::default()
                },
                invoked: Vec::new(),
            }
        }
    }

    impl DesktopBackend for FakeBackend {
        fn list_entries(&mut self) -> io::Result<Vec<EntryDescriptor>> {
            Ok(tessera_protocol::entry_catalog())
        }

        fn get_desktop_context(&mut self) -> io::Result<DesktopContextSnapshot> {
            Ok(self.context.clone())
        }

        fn invoke_entry(
            &mut self,
            id: &str,
            params: Value,
        ) -> io::Result<(String, EntryRisk, Value)> {
            let desc = tessera_protocol::entry_descriptor(id)
                .ok_or_else(|| io::Error::other("unknown entry"))?;
            self.invoked.push((id.to_string(), params));
            Ok((id.to_string(), desc.risk, json!({ "ok": true })))
        }
    }

    struct FixedConfirm {
        allow: bool,
        prompted: Vec<String>,
    }

    impl ConfirmationHandler<FakeBackend> for FixedConfirm {
        fn confirm(
            &mut self,
            _backend: &mut FakeBackend,
            entry: &EntryDescriptor,
            _params: &Value,
            _rationale: &str,
        ) -> Result<bool, String> {
            self.prompted.push(entry.id.clone());
            Ok(self.allow)
        }
    }

    #[test]
    fn test_inv_nora_gates_sensitive_and_disruptive_entries() {
        // 1. Reversible action executes immediately without confirmation.
        let mut steward = Steward::new(
            FakeBackend::new(),
            LocalIntentProvider,
            FixedConfirm {
                allow: false,
                prompted: Vec::new(),
            },
        );
        let report = steward.handle("set volume to 45%").unwrap();
        assert_eq!(report.executions.len(), 1);
        assert_eq!(report.executions[0].entry_id, "audio.set_volume");
        assert_eq!(report.executions[0].status, StepStatus::Executed);
        assert!(steward.confirm.prompted.is_empty());
        assert_eq!(steward.backend.invoked.len(), 1);

        // 2. Disruptive action (window.close) MUST prompt and refuse when denied.
        let report = steward.handle("关闭当前窗口").unwrap();
        assert_eq!(report.executions.len(), 1);
        assert_eq!(report.executions[0].entry_id, "window.close");
        assert_eq!(report.executions[0].risk, EntryRisk::Disruptive);
        assert_eq!(report.executions[0].status, StepStatus::DeniedByUser);
        assert_eq!(steward.confirm.prompted, vec!["window.close"]);
        assert_eq!(steward.backend.invoked.len(), 1);

        // 3. Sensitive action (session.power_off) MUST prompt and refuse when denied.
        let report = steward.handle("power off").unwrap();
        assert_eq!(report.executions.len(), 1);
        assert_eq!(report.executions[0].entry_id, "session.power_off");
        assert_eq!(report.executions[0].risk, EntryRisk::Sensitive);
        assert_eq!(report.executions[0].status, StepStatus::DeniedByUser);
        assert_eq!(
            steward.confirm.prompted,
            vec!["window.close", "session.power_off"]
        );
        assert_eq!(steward.backend.invoked.len(), 1);

        // 4. When explicitly confirmed, Sensitive action executes cleanly.
        steward.confirm.allow = true;
        let report = steward.handle("静音麦克风").unwrap();
        assert_eq!(report.executions.len(), 1);
        assert_eq!(report.executions[0].entry_id, "audio.toggle_mic_mute");
        assert_eq!(report.executions[0].status, StepStatus::Executed);
        assert_eq!(steward.backend.invoked.len(), 2);
    }
}
