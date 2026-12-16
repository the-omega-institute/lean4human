//! Bind a deployment credential to the selected app and its managed image fields.
use crate::deploy::{app_identity, linked_stats, update_spec};
use crate::policy;
use crate::release::{manifest_digests, service_update, target_from_environment, Target};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::fs::File;

// verus-boundary 5d3c5726cfb846e07cf430c54bddc1eb7bdb47f437d11d4d07d86cad472da300 Serializes the NyxID exact-value rule using the supplied JSON value.
fn exact(value: &Value) -> Value {
    json!({"type":"exact","value":value})
}

// verus-boundary 8ca7216d6fc346258433ade6b37669aa40d5d8063d4bdca288017ce54e56c230 Serializes the NyxID closed-object rule with every serialized property required.
fn closed(properties: Map<String, Value>) -> Value {
    let mut required: Vec<_> = properties.keys().cloned().collect();
    required.sort();
    json!({"type":"object","properties":properties,"required":required})
}

// verus-boundary b481e43775b45c93d2a602ff47b4ebb60fd4a563a7c5604dac69fd2285167d56 Maps each input JSON property to the NyxID exact-value rule.
fn pin_fields(value: &Value) -> Result<Map<String, Value>> {
    Ok(value
        .as_object()
        .context("Expected an object in the deployment specification")?
        .iter()
        .map(|(key, value)| (key.clone(), exact(value)))
        .collect())
}

// verus-boundary c035a9fa71c195ff388704d1f24b7dfda71cddf83bfa77ef636b6c0457079dee Translates chrono-cd JSON and operation listings into NyxID rules using app_identity, update_spec, manifest_digests, scoped_service and scoped_operation.
pub fn scope_inputs(target: &Target, baseline: &Value, listings: &Value) -> Result<Value> {
    let listings = listings
        .as_array()
        .context("Expected the chrono-cd service listing")?;
    let service = listings.first().unwrap_or(&Value::Null);
    ensure!(
        policy::scoped_service(
            u32::try_from(listings.len()).unwrap_or(u32::MAX),
            service["service_slug"] == "chrono-cd"
        ),
        "The deployment key must be bound exclusively to chrono-cd"
    );
    let spec = if baseline.get("spec").is_some() {
        ensure!(
            app_identity(baseline, target),
            "The live app identity does not match the configured target"
        );
        let mut owned = json!({});
        for kind in ["web", "api"] {
            owned[format!("{}-{kind}", target.prefix)] =
                service_update(target, kind, &format!("{}-{kind}", target.image_prefix));
        }
        update_spec(baseline, &owned)?
    } else {
        manifest_digests(target, baseline)
            .context("The create manifest does not match this repository’s release target")?;
        baseline.clone()
    };
    let mut services = pin_fields(&spec["services"])?;
    let managed = ["web", "api"].map(|kind| format!("{}-{kind}", target.prefix));
    for name in managed.into_iter().chain(linked_stats(target, baseline)?) {
        let mut fields = pin_fields(&spec["services"][&name])?;
        fields.insert("image".into(), json!({"type":"string","max_length":512}));
        services.insert(name, closed(fields));
    }
    let mut fields = pin_fields(&spec)?;
    fields.insert("services".into(), closed(services));
    let body = closed(fields);
    let path = json!({"project":exact(&json!(target.project)), "app":exact(&json!(target.app))});
    let query = if target.org.is_empty() {
        json!({})
    } else {
        json!({"org_id":{"required":true,"rule":exact(&json!(target.org))}})
    };
    let operations = service["operations"]
        .as_array()
        .context("Expected the chrono-cd operations")?;
    let mut inputs = Map::new();
    for (method, suffix) in [("GET", ""), ("PUT", ""), ("GET", "/status")] {
        let route = format!("/api/v1/projects/{{project}}/apps/{{app}}{suffix}");
        let mut matches = operations
            .iter()
            .filter(|op| op["method"] == method && op["path"] == route);
        let first = matches.next();
        let endpoint = first
            .and_then(|op| op["endpoint_id"].as_str())
            .unwrap_or_default();
        let count = usize::from(first.is_some()) + matches.count();
        ensure!(
            policy::scoped_operation(
                u32::try_from(count).unwrap_or(u32::MAX),
                !endpoint.is_empty(),
                inputs.contains_key(endpoint)
            ),
            "Expected one uniquely identified chrono-cd operation for {method} {route}"
        );
        let mut rules = json!({"path":path,"query":query});
        if method == "PUT" {
            rules["body"] = body.clone();
        }
        inputs.insert(endpoint.into(), rules);
    }
    Ok(Value::Object(inputs))
}

// verus-boundary de6beecae37ea1985ae12d0ffdcd2f08354c23917542fbef6d91bf8fef913934 Reads two JSON inputs from files and writes the generated scope as JSON to stdout.
pub fn run(args: &[String]) -> Result<()> {
    let [baseline, operations] = args else {
        anyhow::bail!("usage: scope <live-app-or-create-manifest.json> <operations.json>");
    };
    let inputs = scope_inputs(
        &target_from_environment()?,
        &serde_json::from_reader(File::open(baseline)?)?,
        &serde_json::from_reader(File::open(operations)?)?,
    )?;
    println!("{}", serde_json::to_string_pretty(&inputs)?);
    Ok(())
}
