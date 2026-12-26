use serde_json::Value;

// Validates the schema keywords used by the owned tool catalog. Handlers still
// validate nested domain payloads such as targets, locators and outcome records.
pub(super) fn validate(value: &Value, schema: &Value, field: &str) -> Result<(), String> {
    fn matches_type(value: &Value, kind: &str) -> bool {
        match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            _ => false,
        }
    }

    let valid_type = match &schema["type"] {
        Value::String(kind) => matches_type(value, kind),
        Value::Array(kinds) => kinds
            .iter()
            .filter_map(Value::as_str)
            .any(|kind| matches_type(value, kind)),
        _ => true,
    };
    if !valid_type {
        return Err(format!("{field} has the wrong type"));
    }
    if schema
        .get("const")
        .is_some_and(|expected| expected != value)
        || schema["enum"]
            .as_array()
            .is_some_and(|choices| !choices.contains(value))
    {
        return Err(format!("{field} has an unsupported value"));
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema["required"].as_array() {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    return Err(format!("{field}.{name} is required"));
                }
            }
        }
        for (name, item) in object {
            if let Some(property) = schema["properties"].get(name) {
                validate(item, property, &format!("{field}.{name}"))?;
            } else if schema["additionalProperties"] == false {
                return Err(format!("{field} contains an unknown property"));
            }
        }
    }
    if let Some(items) = value.as_array() {
        if schema["minItems"]
            .as_u64()
            .is_some_and(|min| (items.len() as u64) < min)
        {
            return Err(format!("{field} contains too few items"));
        }
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                validate(item, item_schema, &format!("{field}[{index}]"))?;
            }
        }
    }
    if let Some(text) = value.as_str()
        && schema["minLength"]
            .as_u64()
            .is_some_and(|min| (text.chars().count() as u64) < min)
    {
        return Err(format!("{field} is too short"));
    }
    if let Some(number) = value.as_f64()
        && (schema["minimum"].as_f64().is_some_and(|min| number < min)
            || schema["maximum"].as_f64().is_some_and(|max| number > max))
    {
        return Err(format!("{field} is outside the accepted range"));
    }
    Ok(())
}
