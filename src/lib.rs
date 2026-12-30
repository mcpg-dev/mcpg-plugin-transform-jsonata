//! JSONata transform plugin.
//!
//! Applies a configured JSONata expression to a JSON value. Stateless apart
//! from the manifest — the expression + options arrive per call in `config`,
//! so one instance serves both the global transform chain (pre/post dispatch)
//! and the pipeline `plugin_transform` bridge. Pure compute; no host calls.

use jsonata_core::evaluator::{Evaluator, EvaluatorError};
use mcpg_plugin_protocol::{PluginContext, PluginManifest, TransformResult, firstparty_manifest};
use mcpg_plugin_sdk::ffi::SyncTransform;
use serde::Deserialize;
use serde_json::Value;

const DEFAULT_MAX_OUTPUT_BYTES: usize = 1_048_576;

/// Which dispatch phase(s) a global transform fires on. Ignored by the
/// pipeline bridge (the host calls `transform_result` directly there).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Arguments,
    Result,
    #[default]
    Both,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonataConfig {
    /// The JSONata expression to evaluate against the input value.
    expression: String,
    #[serde(default)]
    phase: Phase,
    #[serde(default = "default_max_output_bytes")]
    max_output_bytes: usize,
}

fn default_max_output_bytes() -> usize {
    DEFAULT_MAX_OUTPUT_BYTES
}

pub struct JsonataTransform {
    manifest: PluginManifest,
}

impl JsonataTransform {
    pub fn new(_config_json: &str) -> Self {
        Self {
            manifest: firstparty_manifest! {
                id: "dev.mcpg.transform.jsonata",
                name: "JSONata Transform",
                class: Transform,
            },
        }
    }

    fn run(&self, value: &Value, config: &Value, phase: Phase) -> TransformResult {
        let cfg: JsonataConfig = match serde_json::from_value(config.clone()) {
            Ok(c) => c,
            Err(e) => {
                return TransformResult::Error {
                    message: format!("jsonata transform config: {e}"),
                };
            }
        };
        // Global-mode phase gating; pipeline-mode always calls transform_result.
        if cfg.phase != Phase::Both && cfg.phase != phase {
            return TransformResult::Unchanged;
        }
        match apply_jsonata(&cfg.expression, value, cfg.max_output_bytes) {
            Ok(value) => TransformResult::Modified { value },
            Err(message) => TransformResult::Error { message },
        }
    }
}

impl SyncTransform for JsonataTransform {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn transform_arguments(
        &self,
        _ctx: &PluginContext,
        arguments: &Value,
        config: &Value,
    ) -> TransformResult {
        self.run(arguments, config, Phase::Arguments)
    }

    fn transform_result(
        &self,
        _ctx: &PluginContext,
        result: &Value,
        config: &Value,
    ) -> TransformResult {
        self.run(result, config, Phase::Result)
    }
}

/// Evaluate `expression` against `input`, returning the transformed JSON.
/// Bounded by `max_output_bytes` so a fan-out expression can't exhaust memory.
fn apply_jsonata(
    expression: &str,
    input: &Value,
    max_output_bytes: usize,
) -> Result<Value, String> {
    let ast = jsonata_core::parser::parse(expression)
        .map_err(|e| failure("the expression is not valid JSONata", &e))?;
    let input_str =
        serde_json::to_string(input).map_err(|_| "the input is not valid JSON".to_owned())?;
    let data = jsonata_core::value::JValue::from_json_str(&input_str)
        .map_err(|_| "the input is not valid JSON".to_owned())?;
    let out = Evaluator::new().evaluate(&ast, &data).map_err(|e| {
        own_message(&e)
            .unwrap_or_else(|| failure("the expression has no result for this input", &e))
    })?;
    let out_str = out
        .to_json_string()
        .map_err(|_| "the result of the expression is not valid JSON".to_owned())?;
    if out_str.len() > max_output_bytes {
        return Err(format!(
            "jsonata output {} bytes exceeds max_output_bytes ({max_output_bytes})",
            out_str.len()
        ));
    }
    serde_json::from_str(&out_str)
        .map_err(|_| "the result of the expression is not valid JSON".to_owned())
}

/// The message that the expression itself gives to `$error()` or `$assert()`:
/// the operator wrote it for the caller. The library puts it alone behind the
/// code of the function, and a fixed text there when there is no message.
fn own_message(error: &EvaluatorError) -> Option<String> {
    let EvaluatorError::EvaluationError(text) = error else {
        return None;
    };
    [
        ("D3137: ", "$error() function evaluated"),
        ("D3141: ", "$assert() statement failed"),
    ]
    .iter()
    .find_map(|(code, no_message)| {
        text.strip_prefix(code)
            .filter(|message| message != no_message)
            .map(str::to_owned)
    })
}

/// `sentence`, with the code of the JSONata error (`T2001`) when it has one.
/// The rest of the library's text quotes the expression and its values, and
/// the caller of a tool reads this message.
fn failure(sentence: &str, error: &dyn std::fmt::Display) -> String {
    let text = error.to_string();
    let code = text.split(": ").take(2).find(|part| {
        part.len() == 5
            && part.starts_with(['D', 'S', 'T', 'U'])
            && part[1..].bytes().all(|b| b.is_ascii_digit())
    });
    match code {
        Some(code) => format!("{sentence} ({code})"),
        None => sentence.to_owned(),
    }
}

// cdylib export — gated so a plain workspace build emits only the rlib (no
// duplicate `mcpg_plugin_register` symbol across plugin crates).
#[cfg(any(feature = "cdylib-export", feature = "static-firstparty"))]
mcpg_plugin_sdk::declare_plugin! {
    plugin_id: "dev.mcpg.transform.jsonata",
    plugin_version: env!("CARGO_PKG_VERSION"),
    descriptor_yaml: include_str!("../plugin.yaml"),
    capabilities: &[],
    entities: [
        transform as xform {
            inner_name: "",
            plugin_type: JsonataTransform,
            factory: |cfg: &str, _host: ::mcpg_plugin_sdk::HostHandle| JsonataTransform::new(cfg),
        },
    ],
}

#[cfg(test)]
mod tests;
