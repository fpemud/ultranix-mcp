//! `tools/call` against `Providers::empty()`: every provider-backed tool
//! degrades to a typed `-32010 ProviderUnavailable` error instead of
//! panicking or failing silently (providers/mod.rs contract).

mod common;

use common::{
    TOOLS, args, assert_error_code, assert_success, call, is_provider_backed, valid_args,
};
use serde_json::json;
use ultranix_mcp::providers::Providers;

const PROVIDER_UNAVAILABLE: i32 = -32010;

/// The 27 provider-backed tools must each return -32010 when their backend
/// slot is `None`.
#[tokio::test]
async fn provider_backed_tools_return_provider_unavailable() {
    let providers = Providers::empty();
    let mut covered = 0;
    for (name, _cat) in TOOLS {
        if !is_provider_backed(name) {
            continue;
        }
        covered += 1;
        let res = call(name, valid_args(name), &providers).await;
        assert_error_code(&res, &[PROVIDER_UNAVAILABLE], name);
    }
    assert_eq!(
        covered, 27,
        "catalog drift: expected 27 provider-backed tools"
    );
}

/// Server-core tools never report -32010 - they have no provider slot.
#[tokio::test]
async fn server_core_tools_never_report_provider_unavailable() {
    let providers = Providers::empty();
    for (name, _cat) in TOOLS {
        if is_provider_backed(name) {
            continue;
        }
        let res = call(name, valid_args(name), &providers).await;
        if let Err(e) = res {
            assert_ne!(
                e.code.0, PROVIDER_UNAVAILABLE,
                "{name}: server-core tool must not yield -32010"
            );
        }
    }
}

/// The pure server-core tools succeed even with an empty registry.
#[tokio::test]
async fn sleep_metrics_spatial_focus_succeed_without_providers() {
    let providers = Providers::empty();
    for name in ["sleep", "set_spatial_focus"] {
        let res = call(name, valid_args(name), &providers).await;
        assert_success(&res, name);
    }
}

/// Invalid input still beats the provider check when schema validation
/// runs first - at minimum it must not be reported as -32010 success.
/// (Ordering is implementation-defined; we only pin that an invalid call
/// cannot succeed.)
#[tokio::test]
async fn invalid_args_with_empty_providers_do_not_succeed() {
    let providers = Providers::empty();
    for (name, _cat) in TOOLS {
        if !is_provider_backed(name) {
            continue;
        }
        let res = call(name, common::invalid_args(name), &providers).await;
        assert!(res.is_err(), "{name}: invalid args must not return Ok");
    }
}
