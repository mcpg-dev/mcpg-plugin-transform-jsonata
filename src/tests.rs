use mcpg_plugin_protocol::{PluginContext, PluginIdentity, TransformResult};
use mcpg_plugin_sdk::ffi::SyncTransform;
use serde_json::json;

use super::JsonataTransform;

fn ctx() -> PluginContext {
    PluginContext {
        request_id: "t".into(),
        session_id: None,
        tool_name: "x".into(),
        surface: "tool".into(),
        identity: PluginIdentity {
            kind: "anonymous".into(),
            trust_level: "unauthenticated".into(),
            subject_id: None,
            auth_provider: None,
            issuer: None,
            roles: Vec::new(),
            groups: Vec::new(),
            scopes: Vec::new(),
            attributes: Default::default(),
        },
        transport: "http".into(),
    }
}

#[test]
fn restructures_and_aggregates() {
    let p = JsonataTransform::new("{}");
    let cfg = json!({ "expression": r#"{ "names": items.name, "total": $sum(items.qty), "count": $count(items) }"# });
    let input = json!({ "items": [ {"name":"a","qty":2}, {"name":"b","qty":3} ] });
    match p.transform_result(&ctx(), &input, &cfg) {
        TransformResult::Modified { value } => {
            assert_eq!(value, json!({ "names": ["a","b"], "total": 5, "count": 2 }));
        }
        other => panic!("expected Modified, got {other:?}"),
    }
}

#[test]
fn projects_array_field() {
    let p = JsonataTransform::new("{}");
    let cfg = json!({ "expression": "orders.id" });
    let input = json!({ "orders": [ {"id":1}, {"id":2}, {"id":3} ] });
    match p.transform_result(&ctx(), &input, &cfg) {
        TransformResult::Modified { value } => assert_eq!(value, json!([1, 2, 3])),
        other => panic!("expected Modified, got {other:?}"),
    }
}

#[test]
fn phase_gating() {
    let p = JsonataTransform::new("{}");
    let cfg = json!({ "expression": "x", "phase": "result" });
    // phase=result: transform_arguments is a no-op, transform_result fires.
    assert!(matches!(
        p.transform_arguments(&ctx(), &json!({"x":1}), &cfg),
        TransformResult::Unchanged
    ));
    assert!(matches!(
        p.transform_result(&ctx(), &json!({"x":1}), &cfg),
        TransformResult::Modified { .. }
    ));
}

#[test]
fn missing_expression_is_error() {
    let p = JsonataTransform::new("{}");
    assert!(matches!(
        p.transform_result(&ctx(), &json!({}), &json!({})),
        TransformResult::Error { .. }
    ));
}

#[test]
fn output_cap_is_enforced() {
    let p = JsonataTransform::new("{}");
    // A range fans out well beyond the tiny cap.
    let cfg = json!({ "expression": "[1..1000]", "max_output_bytes": 16 });
    assert!(matches!(
        p.transform_result(&ctx(), &json!({}), &cfg),
        TransformResult::Error { .. }
    ));
}

#[test]
fn malformed_expression_is_error() {
    let p = JsonataTransform::new("{}");
    let cfg = json!({ "expression": "{ this is not jsonata (" });
    assert!(matches!(
        p.transform_result(&ctx(), &json!({}), &cfg),
        TransformResult::Error { .. }
    ));
}

#[test]
fn unknown_config_key_is_rejected() {
    // deny_unknown_fields: a typo'd / stray config key must fail the parse
    // (fail-closed) rather than being silently ignored.
    let p = JsonataTransform::new("{}");
    let cfg = json!({ "expression": "x", "phasee": "result" });
    assert!(matches!(
        p.transform_result(&ctx(), &json!({"x":1}), &cfg),
        TransformResult::Error { .. }
    ));
}

fn eval(expression: &str, input: serde_json::Value) -> Result<serde_json::Value, String> {
    let cfg = json!({ "expression": expression });
    match JsonataTransform::new("{}").transform_result(&ctx(), &input, &cfg) {
        TransformResult::Modified { value } => Ok(value),
        TransformResult::Error { message } => Err(message),
        other => panic!("{expression}: expected Modified or Error, got {other:?}"),
    }
}

/// The engine quotes the expression and its values; the message does not.
#[test]
fn an_error_has_a_code_and_not_the_values() {
    for (expression, want) in [
        (
            r#"$number("in-the-text" & x)"#,
            "the expression has no result for this input (D3030)",
        ),
        // The two functions that give the caller a message of the operator.
        (
            r#"$error("Order " & x & " is closed: ask sales")"#,
            "Order 1 is closed: ask sales",
        ),
        (r#"$assert(x = 2, "x must be 2")"#, "x must be 2"),
        (
            "$assert(x = 2)",
            "the expression has no result for this input (D3141)",
        ),
        (
            "$error()",
            "the expression has no result for this input (D3137)",
        ),
        // The argument of $error() fails, so it has no message.
        (
            r#"$error("in-the-text" + x)"#,
            "the expression has no result for this input (T2001)",
        ),
        (
            r#"$eval('$error("in-the-text")')"#,
            "the expression has no result for this input (D3121)",
        ),
        (
            r#""in-the-text" & ("#,
            "the expression is not valid JSONata (S0203)",
        ),
    ] {
        assert_eq!(eval(expression, json!({"x": 1})), Err(want.to_owned()));
    }
}
