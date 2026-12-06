//! The tool catalogue (`agent/protocol/tools.json`), embedded at build time.

use once_cell::sync::Lazy;
use serde_json::Value;

pub const TOOLS_JSON: &str = include_str!("../../protocol/tools.json");

pub static CATALOG: Lazy<Value> = Lazy::new(|| serde_json::from_str(TOOLS_JSON).expect("agent/protocol/tools.json is valid JSON"));

pub fn all() -> &'static [Value] {
    CATALOG["tools"].as_array().map(|v| v.as_slice()).unwrap_or(&[])
}

pub fn find(name: &str) -> Option<&'static Value> {
    all().iter().find(|t| t["name"] == name)
}

pub fn group_names() -> Vec<String> {
    CATALOG["groups"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

/// Seconds to wait for a tool before giving up (compile and installs take long).
pub fn timeout_secs(name: &str) -> u64 {
    find(name).and_then(|t| t["timeoutSecs"].as_u64()).unwrap_or(120)
}

/// Tools in the given groups (`None` or a list containing "all" = every tool).
pub fn selected(groups: Option<&[String]>) -> Vec<&'static Value> {
    selected_in(&CATALOG, groups)
}

/// Like [`selected`] for another catalogue, e.g. the one a running VellTeX serves.
pub fn selected_in<'a>(catalog: &'a Value, groups: Option<&[String]>) -> Vec<&'a Value> {
    catalog["tools"]
        .as_array()
        .map(|v| v.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter(|t| match groups {
            None => true,
            Some(g) => g.iter().any(|x| x == "all" || t["group"].as_str() == Some(x.as_str())),
        })
        .collect()
}

/// [`timeout_secs`] in another catalogue.
pub fn timeout_secs_in(catalog: &Value, name: &str) -> u64 {
    catalog["tools"].as_array().and_then(|v| v.iter().find(|t| t["name"] == name)).and_then(|t| t["timeoutSecs"].as_u64()).unwrap_or(120)
}

/// The tool as an MCP `Tool` object.
pub fn to_mcp(t: &Value) -> Value {
    let mut ann = t.get("annotations").cloned().unwrap_or_else(|| serde_json::json!({}));
    if let Some(o) = ann.as_object_mut() {
        o.insert("title".into(), t["title"].clone());
        // MCP defaults: destructiveHint=true and openWorldHint=true when absent; state them explicitly.
        if !o.contains_key("readOnlyHint") {
            o.insert("readOnlyHint".into(), Value::Bool(false));
        }
        if !o.contains_key("destructiveHint") {
            o.insert("destructiveHint".into(), Value::Bool(false));
        }
        if !o.contains_key("openWorldHint") {
            o.insert("openWorldHint".into(), Value::Bool(false));
        }
    }
    serde_json::json!({
        "name": t["name"],
        "title": t["title"],
        "description": t["description"],
        "inputSchema": t["inputSchema"],
        "annotations": ann,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_well_formed() {
        let names: Vec<&str> = all().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.len() >= 30);
        let groups = group_names();
        let mut seen = std::collections::HashSet::new();
        for t in all() {
            let name = t["name"].as_str().unwrap();
            assert!(seen.insert(name), "duplicate tool {name}");
            assert!(!name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'), "bad name {name}");
            assert!(groups.contains(&t["group"].as_str().unwrap().to_string()), "{name}: unknown group");
            assert!(t["description"].as_str().unwrap().len() > 20, "{name}: description too short");
            let schema = &t["inputSchema"];
            assert_eq!(schema["type"], "object", "{name}: schema must be an object");
            assert!(schema["properties"].is_object(), "{name}: properties missing");
            for r in schema["required"].as_array().into_iter().flatten() {
                assert!(schema["properties"].get(r.as_str().unwrap()).is_some(), "{name}: required {r} not in properties");
            }
            // Keep schemas portable (Gemini/OpenAI function calling): no $ref / oneOf / anyOf.
            let s = schema.to_string();
            for bad in ["$ref", "oneOf", "anyOf", "allOf"] {
                assert!(!s.contains(bad), "{name}: uses {bad}");
            }
        }
    }

    #[test]
    fn group_selection() {
        assert_eq!(selected(None).len(), all().len());
        assert_eq!(selected(Some(&["all".to_string()])).len(), all().len());
        let core = selected(Some(&["core".to_string()]));
        assert!(core.iter().all(|t| t["group"] == "core"));
        assert!(core.iter().any(|t| t["name"] == "compile"));
    }
}
