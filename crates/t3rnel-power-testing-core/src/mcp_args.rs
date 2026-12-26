//! Checks the arguments of an MCP tool call against the tool's published input schema.

use crate::mcp_catalog::find_mcp_tool;
use crate::mcp_routes::McpRouteError;
use serde_json::Value;

/// Validate `args` against the tool's published inputSchema: required keys
/// present and non-null, no undeclared keys, and declared JSON types honoured
/// (a string "false" is not a boolean). Both the hosted `/mcp` facade and the
/// stdio `t3pt-mcp` proxy funnel through `mcp_route_for_tool`, so enforcing
/// here holds every caller to the same contract.
pub(crate) fn validate_mcp_args(name: &str, args: &Value) -> Result<(), McpRouteError> {
    let Some(def) = find_mcp_tool(name) else {
        return Ok(());
    };
    let schema = &def.input_schema;
    let Some(obj) = args.as_object() else {
        return Err(McpRouteError::invalid_params(format!(
            "arguments for '{name}' must be a JSON object"
        )));
    };
    let props = schema
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for key in obj.keys() {
        if !props.contains_key(key) {
            return Err(McpRouteError::invalid_params(format!(
                "unknown argument '{key}' for tool '{name}'"
            )));
        }
    }
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            match obj.get(key) {
                None | Some(Value::Null) => {
                    return Err(McpRouteError::invalid_params(format!(
                        "missing required argument '{key}' for tool '{name}'"
                    )));
                }
                _ => {}
            }
        }
    }
    for (key, val) in obj {
        let Some(prop) = props.get(key) else { continue };
        let ty = prop.get("type").and_then(Value::as_str).unwrap_or("");
        let ok = match ty {
            "string" => val.is_string(),
            "integer" => val.as_i64().is_some() || val.as_u64().is_some(),
            "number" => val.is_number(),
            "boolean" => val.is_boolean(),
            "object" => val.is_object(),
            "array" => val.is_array(),
            _ => true,
        };
        if !ok {
            return Err(McpRouteError::invalid_params(format!(
                "argument '{key}' for tool '{name}' must be {ty}, got {}",
                match val {
                    Value::Null => "null".to_string(),
                    Value::Bool(_) => "boolean".to_string(),
                    Value::Number(_) => "number".to_string(),
                    Value::String(_) => "string".to_string(),
                    Value::Array(_) => "array".to_string(),
                    Value::Object(_) => "object".to_string(),
                }
            )));
        }
        if let Some(variants) = prop.get("enum").and_then(Value::as_array) {
            if !variants.iter().any(|v| v == val) {
                return Err(McpRouteError::invalid_params(format!(
                    "argument '{key}' for tool '{name}' must be one of {variants:?}"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::mcp_routes::mcp_route_for_tool;
    use serde_json::json;

    #[test]
    fn schema_validation_rejects_missing_required_unknown_and_mistyped_args() {
        // Missing required: used to fall through to "/api/v1/projects/" (list).
        let err = mcp_route_for_tool("t3pt_project_get", &json!({})).unwrap_err();
        assert_eq!(err.code, -32602);
        assert!(err.message.contains("project_id"), "{}", err.message);

        // Unknown argument refused by name.
        let err = mcp_route_for_tool(
            "t3pt_findings",
            &json!({"project_id": "p1", "bogus_arg": 1}),
        )
        .unwrap_err();
        assert!(err.message.contains("bogus_arg"), "{}", err.message);

        // Boolean given as a string is refused, not coerced to true.
        let err = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "auto_start": "false"}),
        )
        .unwrap_err();
        assert!(err.message.contains("auto_start"), "{}", err.message);

        // Integer given as a string is refused.
        let err = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "max_cycles": "12"}),
        )
        .unwrap_err();
        assert!(err.message.contains("max_cycles"), "{}", err.message);

        // Null for a required argument is refused.
        let err = mcp_route_for_tool(
            "t3pt_run_start",
            &json!({"run_id": null}),
        )
        .unwrap_err();
        assert!(err.message.contains("run_id"), "{}", err.message);

        // Well-formed calls still route.
        let ok = mcp_route_for_tool(
            "t3pt_run_create",
            &json!({"project_id": "p1", "name": "r", "auto_start": false, "max_cycles": 3}),
        )
        .unwrap();
        assert_eq!(ok.method, "POST");
    }
}
