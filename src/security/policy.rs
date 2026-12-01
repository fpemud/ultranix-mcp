//! Runtime access-control policy - `--readonly` and per-tool allow/deny
//! lists (docs/adr/0010-policy-controls.md).
//!
//! The policy is built from CLI flags at startup. For every `tools/list`
//! and `tools/call` the resolved default [`Role`] decides whether the tool
//! is advertised and executable.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// Top-level policy - the default role applies to every stdio caller.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    #[serde(default)]
    pub default_role: Role,
}

/// The effective role: a set of allowed/denied tools plus a readonly
/// shortcut.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    /// Shortcut that implicitly allows only the non-mutating tools.
    #[serde(default)]
    pub readonly: bool,
    /// If `Some`, only these tools are visible/callable (unioned with
    /// the readonly preset when `readonly` is true). `None` means no
    /// tool-specific allowlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_tools: Option<HashSet<String>>,
    /// Tools explicitly denied even if they would otherwise be allowed.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub deny_tools: HashSet<String>,
}

impl Policy {
    /// Build from CLI flags. `--readonly`, `--allow-tools`, and
    /// `--deny-tools` mutate the `default_role`.
    pub fn from_cli(readonly: bool, allow: &[String], deny: &[String]) -> Self {
        let mut policy = Self::default();
        if readonly {
            policy.default_role.readonly = true;
        }
        if !allow.is_empty() {
            if readonly {
                // A CLI allowlist augments the readonly preset. This
                // deliberately permits operators to opt individual
                // mutating tools back in.
                policy
                    .default_role
                    .allow_tools
                    .get_or_insert_with(HashSet::new)
                    .extend(allow.iter().cloned());
            } else {
                policy.default_role.allow_tools = Some(allow.iter().cloned().collect());
            }
        }
        policy.default_role.deny_tools.extend(deny.iter().cloned());
        policy.validate();
        policy
    }

    /// Load-time structural validation: unknown tool names in allow/deny
    /// lists are warned (they may be forward-references to newer tool
    /// names or plugin-exposed tools, so they warn rather than abort).
    fn validate(&self) {
        for tool in self
            .default_role
            .deny_tools
            .iter()
            .chain(self.default_role.allow_tools.iter().flatten())
        {
            if crate::tools::category_of(tool).is_none() {
                // Plugin-exposed tool names are valid targets but live
                // outside the static catalog - name grammar distinguishes
                // a plausible plugin tool from a typo.
                let plausible_plugin_name =
                    tool.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                        && tool
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
                if plausible_plugin_name {
                    tracing::debug!(
                        tool = %tool,
                        "policy references a non-catalog name - expected for plugin-exposed tools"
                    );
                } else {
                    tracing::warn!(
                        tool = %tool,
                        "policy references a tool name not in the catalog (typo?)"
                    );
                }
            }
        }
    }

    /// The effective role for a caller - the default role (stdio has no
    /// per-key scoping).
    pub fn resolve(&self) -> &Role {
        &self.default_role
    }

    /// Returns true if `tool` is allowed under `role`.
    pub fn is_tool_allowed(&self, role: &Role, tool: &str) -> bool {
        role.allows(tool)
    }
}

impl Role {
    /// Convenience predicate combining `readonly`, allowlist, and denylist.
    pub fn allows(&self, tool: &str) -> bool {
        if self.deny_tools.contains(tool) {
            return false;
        }
        if self.readonly {
            return readonly_allowlist().contains(&tool)
                || self
                    .allow_tools
                    .as_ref()
                    .is_some_and(|allowed| allowed.contains(tool));
        }
        self.allow_tools
            .as_ref()
            .is_none_or(|allowed| allowed.contains(tool))
    }
}

/// The catalog tools that are safe to expose in `--readonly` mode.
///
/// Strictly observation-only: no input injection, no AT-SPI actions
/// (`invoke_element`), no visible overlay (`screen_highlight`), no
/// process-global state writes (`set_spatial_focus`), no cross-caller
/// disclosure (`clipboard_get`), and no server-state mutation
/// (`plugin_reload`). Operators can opt individual tools back in via
/// `--allow-tools`, which is unioned with this preset for readonly
/// roles.
pub fn readonly_allowlist() -> &'static [&'static str] {
    &[
        "screenshot",
        "screen_info",
        "color_at",
        "get_ui_tree",
        "get_focused_element",
        "find_element",
        "find_text_on_screen",
        "find_icon",
        "wait_for_ui_element",
        "sleep",
        "mouse_get_position",
        "get_windows",
        "get_active_window",
        "plugin_list",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn default_policy_allows_everything() {
        let policy = Policy::from_cli(false, &[], &[]);
        assert!(policy.default_role.allows("mouse_click"));
        assert!(policy.resolve().allows("screenshot"));
    }

    #[test]
    fn cli_allow_replaces_default_and_deny_is_added() {
        let policy = Policy::from_cli(false, &strings(&["screenshot"]), &strings(&["sleep"]));
        assert!(policy.default_role.allows("screenshot"));
        assert!(!policy.default_role.allows("mouse_click"));
        assert!(!policy.default_role.allows("sleep"));
        assert!(!policy.default_role.allows("unknown"));
    }

    #[test]
    fn readonly_preset_and_explicit_cli_allow_are_unioned() {
        let policy = Policy::from_cli(
            true,
            &strings(&["type_text"]),
            &strings(&["screenshot"]),
        );
        assert!(policy.default_role.allows("get_windows"));
        assert!(policy.default_role.allows("type_text"));
        assert!(!policy.default_role.allows("screenshot"));
        assert!(!policy.default_role.allows("mouse_click"));
    }

    #[test]
    fn deny_wins_over_allow() {
        let role = Role {
            allow_tools: Some(strings(&["screenshot"]).into_iter().collect()),
            deny_tools: strings(&["screenshot"]).into_iter().collect(),
            ..Role::default()
        };
        assert!(!role.allows("screenshot"));
        assert!(!role.allows("unknown"));
        assert!(!Policy::default().is_tool_allowed(&role, "screenshot"));
    }

    #[test]
    fn readonly_allowlist_covers_observation_catalog() {
        let allowed = readonly_allowlist();
        assert!(allowed.contains(&"screenshot"));
        assert!(allowed.contains(&"get_windows"));
        // Mutating tools are not observation-only.
        assert!(!allowed.contains(&"mouse_click"));
        assert!(!allowed.contains(&"clipboard_set"));
    }
}
