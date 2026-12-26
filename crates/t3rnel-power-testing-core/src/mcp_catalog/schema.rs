//! Small builders for the JSON schemas of MCP tools. Every field carries a description.

use super::McpToolDef;
use serde_json::{json, Map, Value};

/// One input parameter or output field.
#[derive(Clone)]
pub(super) struct Field {
    name: &'static str,
    schema: Value,
    required: bool,
}

/// `ty` is a JSON type; a trailing `?` also allows null, and `[string]` is a list of strings.
fn typed(ty: &str, description: &str) -> Value {
    if let Some(item) = ty.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return json!({"type": "array", "items": {"type": item}, "description": description});
    }
    match ty.strip_suffix('?') {
        Some(base) => json!({"type": [base, "null"], "description": description}),
        None => json!({"type": ty, "description": description}),
    }
}

/// A required input.
pub(super) fn req(name: &'static str, ty: &str, description: &str) -> Field {
    Field { name, schema: typed(ty, description), required: true }
}

/// An optional input, or an output field that may be absent.
pub(super) fn opt(name: &'static str, ty: &str, description: &str) -> Field {
    Field { name, schema: typed(ty, description), required: false }
}

/// A list whose items have the given fields.
pub(super) fn list(name: &'static str, description: &str, item: Vec<Field>) -> Field {
    let mut items = object(item);
    items["additionalProperties"] = json!(true);
    Field {
        name,
        schema: json!({"type": "array", "description": description, "items": items}),
        required: true,
    }
}

/// A nested object with the given fields.
pub(super) fn nested(name: &'static str, description: &str, fields: Vec<Field>) -> Field {
    let mut schema = object(fields);
    schema["description"] = json!(description);
    Field { name, schema, required: false }
}

impl Field {
    /// An output field whose type depends on the call.
    pub(super) fn any(name: &'static str, description: &str) -> Self {
        Self { name, schema: json!({"description": description}), required: false }
    }

    pub(super) fn one_of(mut self, values: &[&str]) -> Self {
        self.schema["enum"] = json!(values);
        self
    }

    pub(super) fn default(mut self, value: Value) -> Self {
        self.schema["default"] = value;
        self
    }

    pub(super) fn range(mut self, min: i64, max: i64) -> Self {
        self.schema["minimum"] = json!(min);
        self.schema["maximum"] = json!(max);
        self
    }

    /// The object may also be null.
    pub(super) fn nullable(mut self) -> Self {
        self.schema["type"] = json!([self.schema["type"].clone(), "null"]);
        self
    }

    pub(super) fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

pub(super) fn object(fields: Vec<Field>) -> Value {
    let required: Vec<&str> = fields.iter().filter(|f| f.required).map(|f| f.name).collect();
    let properties: Map<String, Value> =
        fields.iter().map(|f| (f.name.to_string(), f.schema.clone())).collect();
    let mut schema = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn tool(name: &'static str, title: &'static str, description: &'static str, input: Vec<Field>, output: Vec<Field>) -> McpToolDef {
    let mut input_schema = object(input);
    input_schema["additionalProperties"] = json!(false);
    McpToolDef {
        name,
        title,
        description,
        core: false,
        read_only: true,
        destructive: false,
        idempotent: true,
        open_world: false,
        input_schema,
        output_schema: object(output),
    }
}

/// A tool that only reads.
pub(super) fn read(name: &'static str, title: &'static str, description: &'static str, input: Vec<Field>, output: Vec<Field>) -> McpToolDef {
    tool(name, title, description, input, output)
}

/// A tool that adds something; calling it twice adds two.
pub(super) fn create(name: &'static str, title: &'static str, description: &'static str, input: Vec<Field>, output: Vec<Field>) -> McpToolDef {
    McpToolDef { read_only: false, idempotent: false, ..tool(name, title, description, input, output) }
}

/// A tool that sets a value; calling it twice with the same input leaves the same state.
pub(super) fn change(name: &'static str, title: &'static str, description: &'static str, input: Vec<Field>, output: Vec<Field>) -> McpToolDef {
    McpToolDef { read_only: false, ..tool(name, title, description, input, output) }
}

/// A tool that ends or removes something.
pub(super) fn destroy(name: &'static str, title: &'static str, description: &'static str, input: Vec<Field>, output: Vec<Field>) -> McpToolDef {
    McpToolDef { read_only: false, destructive: true, ..tool(name, title, description, input, output) }
}

impl McpToolDef {
    /// The tool reaches systems outside the t3pt server.
    pub(super) fn outside(mut self) -> Self {
        self.open_world = true;
        self
    }
}
