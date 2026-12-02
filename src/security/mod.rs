//! Security layer - the request-pipeline defenses from SECURITY.md:
//! runtime access-control policy (`--readonly`, per-tool allow/deny lists).
//! The pinned-binary infrastructure remains for tests/history, but its
//! whitelist is empty: no provider spawns an external helper, so the
//! dedicated spawned-argument sanitizer (`sanitize`) was removed.

use crate::security::policy::Policy;

pub mod policy;
pub mod whitelist;

/// The security subsystem, built once at startup and shared by every tool
/// invocation.
pub struct SecurityContext {
    /// Runtime access-control policy: `--readonly` and per-tool
    /// allow/deny lists on the default role. Applied to every
    /// `tools/list` and `tools/call`.
    pub policy: Policy,
    /// Launch-time `--category` filter mirrored onto the context so the
    /// dispatch path - including plugin-exposed dynamic tools - enforces
    /// it without signature churn (docs/API_VERSIONING.md "Category
    /// Filters"; `None` = all categories enabled).
    pub categories: Option<Vec<String>>,
}

impl SecurityContext {
    /// Build the context for one server process from the resolved runtime
    /// access-control policy.
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            categories: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_constructs_with_default_allow_policy() {
        let ctx = SecurityContext::new(Policy::default());
        assert!(ctx.categories.is_none());
        assert!(ctx.policy.default_role.allows("mouse_click"));
    }
}
