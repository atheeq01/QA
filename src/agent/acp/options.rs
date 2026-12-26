use super::{AcpConnection, resolve_acp_launch_spec};
use crate::agent::provider::ProviderConfig;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// One value advertised by an ACP adapter.
#[derive(Debug, Clone, Serialize)]
pub struct AcpChoice {
    pub id: String,
    pub name: String,
}

/// Model and reasoning choices for one adapter session.
#[derive(Debug, Serialize)]
pub struct AcpModelOptions {
    pub models: Vec<AcpChoice>,
    pub current_model: Option<String>,
    pub reasoning: Vec<AcpChoice>,
    pub current_reasoning: Option<String>,
    pub configuration_error: Option<String>,
    pub capabilities: AcpCapabilities,
}

/// Capabilities reported by the ACP initialize response.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AcpCapabilities {
    pub protocol_version: u64,
    pub can_load_session: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
    pub prompt_images: bool,
    pub advertised_auth_methods: usize,
}

impl AcpCapabilities {
    pub(super) fn from_initialize(response: &Value) -> Self {
        Self {
            protocol_version: response["protocolVersion"].as_u64().unwrap_or_default(),
            can_load_session: response.pointer("/agentCapabilities/loadSession")
                == Some(&Value::Bool(true)),
            mcp_http: response.pointer("/agentCapabilities/mcpCapabilities/http")
                == Some(&Value::Bool(true)),
            mcp_sse: response.pointer("/agentCapabilities/mcpCapabilities/sse")
                == Some(&Value::Bool(true)),
            prompt_images: response.pointer("/agentCapabilities/promptCapabilities/image")
                == Some(&Value::Bool(true)),
            advertised_auth_methods: response["authMethods"].as_array().map_or(0, Vec::len),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AcpSelection<'a> {
    pub(crate) model: &'a str,
    pub(crate) reasoning: Option<&'a str>,
}

/// Reads adapter capabilities in a temporary session without sending a prompt.
pub fn discover_model_options(
    config: &ProviderConfig,
    model: Option<&str>,
) -> Result<AcpModelOptions, String> {
    let spec = resolve_acp_launch_spec(config.provider, &config.api_base)?;
    let timeout = Duration::from_millis(config.timeout_ms.clamp(2_000, 15_000));
    let mut connection = AcpConnection::spawn_and_initialize(&spec, timeout, None)?;
    let deadline = Instant::now() + timeout;
    let (session, result) = connection.open_session(&[], deadline, None)?;
    let (models, current_model) = models(&result);
    let requested = model.unwrap_or(&config.model);
    let selection = with_legacy_reasoning(
        &result,
        AcpSelection {
            model: requested,
            reasoning: None,
        },
    );
    let update = connection.apply_selection(&session, &result, selection, deadline);
    connection.close_session(&session);
    let (updated, configuration_error) = match update {
        Ok(updated) => (updated, None),
        Err(error) => (None, Some(error)),
    };
    let current_model =
        if configuration_error.is_none() && explicit_value(selection.model).is_some() {
            match_choice(&models, selection.model).or(current_model)
        } else {
            current_model
        };
    let option = selector(updated.as_ref().unwrap_or(&result), "thought_level");
    Ok(AcpModelOptions {
        models,
        current_model,
        reasoning: option.map_or_else(Vec::new, choices),
        current_reasoning: option.and_then(current_value),
        configuration_error,
        capabilities: connection.capabilities.clone(),
    })
}

impl AcpConnection {
    pub(super) fn apply_selection(
        &mut self,
        session: &str,
        result: &Value,
        selection: AcpSelection<'_>,
        deadline: Instant,
    ) -> Result<Option<Value>, String> {
        let selection = with_legacy_reasoning(result, selection);
        let updated = self.select_model(session, result, selection.model, deadline)?;
        let Some(requested) = selection.reasoning.and_then(explicit_value) else {
            return Ok(updated);
        };
        let current = updated.as_ref().unwrap_or(result);
        let option = selector(current, "thought_level")
            .ok_or("This ACP model does not advertise a separate reasoning setting.")?;
        let reasoning_update =
            self.select_option(session, option, requested, "reasoning level", deadline)?;
        Ok(reasoning_update.or(updated))
    }

    fn select_model(
        &mut self,
        session: &str,
        result: &Value,
        requested: &str,
        deadline: Instant,
    ) -> Result<Option<Value>, String> {
        let Some(requested) = explicit_value(requested) else {
            return Ok(None);
        };
        if let Some(option) = selector(result, "model") {
            return self.select_option(session, option, requested, "model", deadline);
        }
        let (available, current) = models(result);
        if current
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(requested))
        {
            return Ok(None);
        }
        let model_id = match_choice(&available, requested)
            .ok_or("The selected model is unavailable in this ACP adapter.")?;
        let id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/set_model",
            "params": {"sessionId": session, "modelId": model_id}
        }))?;
        self.wait_for_response(id, deadline).map(config_update)
    }

    fn select_option(
        &mut self,
        session: &str,
        option: &Value,
        requested: &str,
        label: &str,
        deadline: Instant,
    ) -> Result<Option<Value>, String> {
        if current_value(option).is_some_and(|value| value.eq_ignore_ascii_case(requested)) {
            return Ok(None);
        }
        let config_id = option_id(option).ok_or("ACP configuration is missing an option ID.")?;
        let value = match_choice(&choices(option), requested)
            .ok_or_else(|| format!("The selected {label} is unavailable in this ACP adapter."))?;
        if current_value(option).as_deref() == Some(&value) {
            return Ok(None);
        }
        let id = self.alloc_id();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/set_config_option",
            "params": {"sessionId": session, "configId": config_id, "value": value}
        }))?;
        let updated = self.wait_for_response(id, deadline)?;
        if let Some(confirmed) = config_options(&updated)
            .find(|candidate| option_id(candidate) == Some(config_id))
            .and_then(current_value)
            && confirmed != value
        {
            return Err(format!(
                "The ACP adapter did not apply the selected {label}."
            ));
        }
        Ok(config_update(updated))
    }
}

fn with_legacy_reasoning<'a>(result: &Value, selection: AcpSelection<'a>) -> AcpSelection<'a> {
    let requested = selection.model.trim();
    if !requested.starts_with("gemini-") {
        return selection;
    }
    let Some((model, reasoning)) = requested.rsplit_once('-') else {
        return selection;
    };
    if !matches!(reasoning, "low" | "medium" | "high" | "xhigh") {
        return selection;
    }
    let (available, _) = models(result);
    if match_choice(&available, requested).is_none() && match_choice(&available, model).is_some() {
        return AcpSelection {
            model,
            reasoning: selection.reasoning.or(Some(reasoning)),
        };
    }
    selection
}

fn explicit_value(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && !value.eq_ignore_ascii_case("default")).then_some(value)
}

fn option_id(value: &Value) -> Option<&str> {
    value
        .get("id")
        .or_else(|| value.get("configId"))
        .and_then(Value::as_str)
}

fn config_options(result: &Value) -> impl Iterator<Item = &Value> {
    result
        .get("configOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn config_update(result: Value) -> Option<Value> {
    result
        .get("configOptions")
        .is_some_and(Value::is_array)
        .then_some(result)
}

fn selector<'a>(result: &'a Value, category: &str) -> Option<&'a Value> {
    config_options(result)
        .filter(|option| {
            option
                .get("type")
                .and_then(Value::as_str)
                .is_none_or(|kind| kind == "select")
        })
        .find(|option| {
            option.get("category").and_then(Value::as_str) == Some(category)
                || match category {
                    "model" => matches!(option_id(option), Some("model" | "models")),
                    "thought_level" => matches!(
                        option_id(option),
                        Some(
                            "thought_level"
                                | "reasoning"
                                | "reasoning_effort"
                                | "reasoningEffort"
                                | "thinking_level"
                                | "thinkingLevel"
                        )
                    ),
                    _ => false,
                }
        })
}

fn current_value(option: &Value) -> Option<String> {
    option
        .get("currentValue")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn choices(option: &Value) -> Vec<AcpChoice> {
    option
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|item| {
            item.get("options")
                .and_then(Value::as_array)
                .map_or_else(|| std::slice::from_ref(item), Vec::as_slice)
        })
        .filter_map(|item| choice(item.get("value"), item))
        .collect()
}

fn choice(id: Option<&Value>, item: &Value) -> Option<AcpChoice> {
    let id = id.and_then(Value::as_str)?.trim();
    if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
        return None;
    }
    let name = item
        .get("name")
        .or_else(|| item.get("displayName"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control))
        .unwrap_or(id);
    Some(AcpChoice {
        id: id.to_owned(),
        name: name.to_owned(),
    })
}

fn models(result: &Value) -> (Vec<AcpChoice>, Option<String>) {
    if let Some(option) = selector(result, "model") {
        return (choices(option), current_value(option));
    }
    let Some(models) = result.get("models") else {
        return (Vec::new(), None);
    };
    let choices = models
        .get("availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| choice(item.get("modelId").or_else(|| item.get("id")), item))
        .collect();
    let current = models
        .get("currentModelId")
        .and_then(Value::as_str)
        .map(str::to_owned);
    (choices, current)
}

fn match_choice(choices: &[AcpChoice], requested: &str) -> Option<String> {
    choices
        .iter()
        .find(|choice| choice.id.eq_ignore_ascii_case(requested))
        .or_else(|| {
            choices
                .iter()
                .find(|choice| choice.name.eq_ignore_ascii_case(requested))
        })
        .map(|choice| choice.id.clone())
}
