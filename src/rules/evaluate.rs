use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Supported schema version for `BusinessRule`.
pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

/// Primitive value types supported by the rule engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    Integer(i64),
    Boolean(bool),
    Text(String),
}

impl Value {
    /// Returns the `InputType` corresponding to this value's variant.
    pub fn value_type(&self) -> InputType {
        match self {
            Value::Integer(_) => InputType::Integer,
            Value::Boolean(_) => InputType::Boolean,
            Value::Text(_) => InputType::Text,
        }
    }
}

/// Declared input/expression type variants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputType {
    Integer,
    Boolean,
    Text,
}

/// Rounding mode for basis-points percentage calculations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoundingMode {
    RoundDown,
    HalfUp,
}

/// Single row in a deterministic first-match decision table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRow {
    pub conditions: Vec<Expr>,
    pub result: Expr,
}

/// Single transition rule in a state transition expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitionRule {
    pub from: Expr,
    pub event: Expr,
    pub guard: Option<Expr>,
    pub to: Expr,
}

/// Typed expression AST for rule outputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Expr {
    Input(String),
    Literal(Value),
    Add(Box<Expr>, Box<Expr>),
    Subtract(Box<Expr>, Box<Expr>),
    BasisPoints {
        base: Box<Expr>,
        bps: Box<Expr>,
        rounding: RoundingMode,
    },
    Eq(Box<Expr>, Box<Expr>),
    Ge(Box<Expr>, Box<Expr>),
    And(Vec<Expr>),
    If {
        condition: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
    },
    DecisionTable {
        rows: Vec<DecisionRow>,
        default: Option<Box<Expr>>,
    },
    StateTransition {
        current: Box<Expr>,
        event: Box<Expr>,
        transitions: Vec<TransitionRule>,
        invariants: Vec<Expr>,
    },
}

/// Worked example verifying rule behavior against concrete inputs and outputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkedExample {
    pub name: String,
    pub inputs: BTreeMap<String, Value>,
    pub expected_outputs: BTreeMap<String, Value>,
}

/// Target verification layer for an assertion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Layer {
    Ui,
    Api,
    Sqlite,
    DurableJson,
}

/// Maps a rule output to an observed field in a target layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub layer: Layer,
    pub field: String,
    pub output: String,
}

/// Declarative business rule specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusinessRule {
    pub schema_version: u32,
    pub rule_id: String,
    pub version: u32,
    pub target: String,
    pub ba_version: String,
    pub story_id: String,
    pub source: String,
    pub open_questions: Vec<String>,
    pub inputs: BTreeMap<String, InputType>,
    pub outputs: BTreeMap<String, Expr>,
    pub worked_examples: Vec<WorkedExample>,
    pub assertions: Vec<Assertion>,
}

/// Overall or per-assertion verification verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Verified,
    Failed,
    UnableToVerify,
}

/// Per-assertion comparison outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionResult {
    pub layer: Layer,
    pub field: String,
    pub output: String,
    pub verdict: Verdict,
    pub expected: Option<Value>,
    pub observed: Option<Value>,
    pub detail: String,
}

/// Result of comparing expected rule outputs against observed layer values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub verdict: Verdict,
    pub details: Vec<AssertionResult>,
    pub error: Option<String>,
}

impl BusinessRule {
    /// Validates schema version, metadata, types, examples, and assertions.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(format!(
                "unsupported schema_version: {}",
                self.schema_version
            ));
        }
        if self.rule_id.trim().is_empty() {
            return Err("rule_id must not be empty".to_string());
        }
        if self.version == 0 {
            return Err("version must be greater than 0".to_string());
        }
        if [&self.target, &self.ba_version, &self.story_id, &self.source]
            .iter()
            .any(|field| field.trim().is_empty())
        {
            return Err("target, BA version, linked story, and source are required".into());
        }
        if !self.open_questions.is_empty() {
            return Err(format!(
                "rule has {} unresolved open_questions",
                self.open_questions.len()
            ));
        }
        if self.outputs.is_empty() {
            return Err("outputs must not be empty".to_string());
        }
        if self.worked_examples.is_empty() {
            return Err("worked_examples must not be empty".to_string());
        }
        if self.assertions.is_empty() {
            return Err("assertions must not be empty".to_string());
        }

        for (out_name, expr) in &self.outputs {
            if out_name.trim().is_empty() {
                return Err("output name must not be empty".to_string());
            }
            infer_expr_type(expr, &self.inputs)?;
        }

        let mut seen_assertions = BTreeSet::new();
        for assertion in &self.assertions {
            if assertion.field.trim().is_empty() {
                return Err("assertion field must not be empty".to_string());
            }
            if !self.outputs.contains_key(&assertion.output) {
                return Err(format!(
                    "assertion references unknown output '{}'",
                    assertion.output
                ));
            }
            if !seen_assertions.insert((assertion.layer, assertion.field.as_str())) {
                return Err(format!(
                    "duplicate assertion for ({:?}, '{}')",
                    assertion.layer, assertion.field
                ));
            }
        }

        let mut seen_examples = BTreeSet::new();
        for example in &self.worked_examples {
            if example.name.trim().is_empty() {
                return Err("worked_example name must not be empty".to_string());
            }
            if !seen_examples.insert(example.name.as_str()) {
                return Err(format!("duplicate worked_example '{}'", example.name));
            }
            for out_key in example.expected_outputs.keys() {
                if !self.outputs.contains_key(out_key) {
                    return Err(format!(
                        "worked_example '{}' references unknown output '{}'",
                        example.name, out_key
                    ));
                }
            }
            let actual = evaluate_unchecked(self, &example.inputs)
                .map_err(|e| format!("worked_example '{}' failed evaluation: {e}", example.name))?;
            if actual != example.expected_outputs {
                return Err(format!(
                    "worked_example '{}' mismatch: expected {:?}, got {:?}",
                    example.name, example.expected_outputs, actual
                ));
            }
        }

        Ok(())
    }

    /// Computes a canonical typed-JSON SHA-256 hex digest, including for blocked drafts.
    pub fn hash(&self) -> Result<String, String> {
        let bytes = serde_json::to_vec(self)
            .map_err(|e| format!("canonical JSON serialization failed: {e}"))?;
        let digest = Sha256::digest(&bytes);
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }
}

/// Evaluates a validated `BusinessRule` against concrete input values.
pub fn evaluate(
    rule: &BusinessRule,
    inputs: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>, String> {
    rule.validate()?;
    evaluate_unchecked(rule, inputs)
}

/// Compares expected rule outputs against observed values across layers.
pub fn compare(
    rule: &BusinessRule,
    expected: &BTreeMap<String, Value>,
    observed: &BTreeMap<(Layer, String), Value>,
) -> Comparison {
    if let Err(error) = rule.validate() {
        return Comparison {
            verdict: Verdict::UnableToVerify,
            details: Vec::new(),
            error: Some(error),
        };
    }

    for key in expected.keys() {
        if !rule.outputs.contains_key(key) {
            return Comparison {
                verdict: Verdict::UnableToVerify,
                details: Vec::new(),
                error: Some(format!("unknown expected output '{key}'")),
            };
        }
    }

    let mut details = Vec::with_capacity(rule.assertions.len());
    let mut any_failed = false;
    let mut any_unable = false;

    for assertion in &rule.assertions {
        let exp_opt = expected.get(&assertion.output).cloned();
        let obs_opt = observed
            .get(&(assertion.layer, assertion.field.clone()))
            .cloned();

        let (verdict, detail) = if !rule.outputs.contains_key(&assertion.output) {
            any_unable = true;
            (
                Verdict::UnableToVerify,
                format!("unknown rule output '{}'", assertion.output),
            )
        } else {
            match (&exp_opt, &obs_opt) {
                (None, _) => {
                    any_unable = true;
                    (
                        Verdict::UnableToVerify,
                        format!("missing expected output '{}'", assertion.output),
                    )
                }
                (Some(_), None) => {
                    any_unable = true;
                    (
                        Verdict::UnableToVerify,
                        format!(
                            "missing observed field ({:?}, '{}')",
                            assertion.layer, assertion.field
                        ),
                    )
                }
                (Some(exp_val), Some(obs_val)) => {
                    if infer_expr_type(&rule.outputs[&assertion.output], &rule.inputs).ok()
                        != Some(exp_val.value_type())
                        || exp_val.value_type() != obs_val.value_type()
                    {
                        any_unable = true;
                        (
                            Verdict::UnableToVerify,
                            format!(
                                "type mismatch: expected {:?}, observed {:?}",
                                exp_val.value_type(),
                                obs_val.value_type()
                            ),
                        )
                    } else if exp_val == obs_val {
                        (Verdict::Verified, "matched".to_string())
                    } else {
                        any_failed = true;
                        (
                            Verdict::Failed,
                            format!("value mismatch: expected {exp_val:?}, observed {obs_val:?}"),
                        )
                    }
                }
            }
        };

        details.push(AssertionResult {
            layer: assertion.layer,
            field: assertion.field.clone(),
            output: assertion.output.clone(),
            verdict,
            expected: exp_opt,
            observed: obs_opt,
            detail,
        });
    }

    let verdict = if any_failed {
        Verdict::Failed
    } else if any_unable {
        Verdict::UnableToVerify
    } else {
        Verdict::Verified
    };

    Comparison {
        verdict,
        details,
        error: None,
    }
}

fn evaluate_unchecked(
    rule: &BusinessRule,
    inputs: &BTreeMap<String, Value>,
) -> Result<BTreeMap<String, Value>, String> {
    for key in inputs.keys() {
        if !rule.inputs.contains_key(key) {
            return Err(format!("undeclared input '{key}'"));
        }
    }
    for (name, expected_ty) in &rule.inputs {
        let val = inputs
            .get(name)
            .ok_or_else(|| format!("missing input '{name}'"))?;
        if val.value_type() != *expected_ty {
            return Err(format!(
                "input '{name}' type mismatch: expected {:?}, got {:?}",
                expected_ty,
                val.value_type()
            ));
        }
    }

    let mut out = BTreeMap::new();
    for (name, expr) in &rule.outputs {
        out.insert(name.clone(), eval_expr(expr, inputs)?);
    }
    Ok(out)
}

fn infer_expr_type(expr: &Expr, inputs: &BTreeMap<String, InputType>) -> Result<InputType, String> {
    match expr {
        Expr::Input(name) => inputs
            .get(name)
            .copied()
            .ok_or_else(|| format!("undeclared input '{name}'")),
        Expr::Literal(val) => Ok(val.value_type()),
        Expr::Add(lhs, rhs) | Expr::Subtract(lhs, rhs) => {
            expect_type(lhs, InputType::Integer, inputs, "arithmetic")?;
            expect_type(rhs, InputType::Integer, inputs, "arithmetic")?;
            Ok(InputType::Integer)
        }
        Expr::BasisPoints { base, bps, .. } => {
            expect_type(base, InputType::Integer, inputs, "basis_points")?;
            expect_type(bps, InputType::Integer, inputs, "basis_points")?;
            Ok(InputType::Integer)
        }
        Expr::Eq(lhs, rhs) => {
            let lt = infer_expr_type(lhs, inputs)?;
            let rt = infer_expr_type(rhs, inputs)?;
            if lt != rt {
                return Err(format!("eq type mismatch: {:?} vs {:?}", lt, rt));
            }
            Ok(InputType::Boolean)
        }
        Expr::Ge(lhs, rhs) => {
            expect_type(lhs, InputType::Integer, inputs, "ge")?;
            expect_type(rhs, InputType::Integer, inputs, "ge")?;
            Ok(InputType::Boolean)
        }
        Expr::And(terms) => {
            if terms.is_empty() {
                return Err("and requires at least one operand".to_string());
            }
            for t in terms {
                expect_type(t, InputType::Boolean, inputs, "and")?;
            }
            Ok(InputType::Boolean)
        }
        Expr::If {
            condition,
            then_branch,
            else_branch,
        } => {
            expect_type(condition, InputType::Boolean, inputs, "if condition")?;
            let tt = infer_expr_type(then_branch, inputs)?;
            let et = infer_expr_type(else_branch, inputs)?;
            if tt != et {
                return Err(format!("if branch type mismatch: {:?} vs {:?}", tt, et));
            }
            Ok(tt)
        }
        Expr::DecisionTable { rows, default } => {
            if rows.is_empty() {
                return Err("decision_table requires at least one row".to_string());
            }
            let mut result_ty = None;
            for row in rows {
                if row.conditions.is_empty() {
                    return Err("decision_table row requires at least one condition".to_string());
                }
                for cond in &row.conditions {
                    expect_type(cond, InputType::Boolean, inputs, "decision_table condition")?;
                }
                let rt = infer_expr_type(&row.result, inputs)?;
                match result_ty {
                    None => result_ty = Some(rt),
                    Some(prev) if prev != rt => {
                        return Err(format!(
                            "decision_table result type mismatch: {:?} vs {:?}",
                            prev, rt
                        ));
                    }
                    _ => {}
                }
            }
            let ty = result_ty.expect("non-empty rows");
            if let Some(def) = default {
                let dt = infer_expr_type(def, inputs)?;
                if dt != ty {
                    return Err(format!(
                        "decision_table default type mismatch: {:?} vs {:?}",
                        ty, dt
                    ));
                }
            }
            Ok(ty)
        }
        Expr::StateTransition {
            current,
            event,
            transitions,
            invariants,
        } => {
            if transitions.is_empty() {
                return Err("state_transition requires at least one transition".to_string());
            }
            let cur_ty = infer_expr_type(current, inputs)?;
            let ev_ty = infer_expr_type(event, inputs)?;
            for inv in invariants {
                expect_type(inv, InputType::Boolean, inputs, "invariant")?;
            }
            let mut out_ty = None;
            for tr in transitions {
                expect_type(&tr.from, cur_ty, inputs, "transition from")?;
                expect_type(&tr.event, ev_ty, inputs, "transition event")?;
                if let Some(guard) = &tr.guard {
                    expect_type(guard, InputType::Boolean, inputs, "transition guard")?;
                }
                let tt = infer_expr_type(&tr.to, inputs)?;
                match out_ty {
                    None => out_ty = Some(tt),
                    Some(prev) if prev != tt => {
                        return Err(format!(
                            "state_transition target type mismatch: {:?} vs {:?}",
                            prev, tt
                        ));
                    }
                    _ => {}
                }
            }
            Ok(out_ty.expect("non-empty transitions"))
        }
    }
}

fn expect_type(
    expr: &Expr,
    expected: InputType,
    inputs: &BTreeMap<String, InputType>,
    ctx: &str,
) -> Result<(), String> {
    let actual = infer_expr_type(expr, inputs)?;
    if actual != expected {
        return Err(format!(
            "invalid type in {ctx}: expected {:?}, got {:?}",
            expected, actual
        ));
    }
    Ok(())
}

fn eval_expr(expr: &Expr, inputs: &BTreeMap<String, Value>) -> Result<Value, String> {
    match expr {
        Expr::Input(name) => inputs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("undeclared input '{name}'")),
        Expr::Literal(val) => Ok(val.clone()),
        Expr::Add(lhs, rhs) => {
            let a = eval_int(lhs, inputs)?;
            let b = eval_int(rhs, inputs)?;
            a.checked_add(b)
                .map(Value::Integer)
                .ok_or_else(|| "integer overflow in add".to_string())
        }
        Expr::Subtract(lhs, rhs) => {
            let a = eval_int(lhs, inputs)?;
            let b = eval_int(rhs, inputs)?;
            a.checked_sub(b)
                .map(Value::Integer)
                .ok_or_else(|| "integer overflow in subtract".to_string())
        }
        Expr::BasisPoints {
            base,
            bps,
            rounding,
        } => {
            let base_i64 = eval_int(base, inputs)?;
            let bps_i64 = eval_int(bps, inputs)?;
            let prod = (base_i64 as i128)
                .checked_mul(bps_i64 as i128)
                .ok_or_else(|| "integer overflow in basis_points multiply".to_string())?;
            let scaled = match rounding {
                RoundingMode::RoundDown => prod.div_euclid(10_000),
                RoundingMode::HalfUp => {
                    if prod >= 0 {
                        (prod + 5_000) / 10_000
                    } else {
                        -(((-prod) + 5_000) / 10_000)
                    }
                }
            };
            i64::try_from(scaled)
                .map(Value::Integer)
                .map_err(|_| "integer overflow in basis_points result".to_string())
        }
        Expr::Eq(lhs, rhs) => {
            let lv = eval_expr(lhs, inputs)?;
            let rv = eval_expr(rhs, inputs)?;
            if lv.value_type() != rv.value_type() {
                return Err("eq type mismatch".to_string());
            }
            Ok(Value::Boolean(lv == rv))
        }
        Expr::Ge(lhs, rhs) => {
            let a = eval_int(lhs, inputs)?;
            let b = eval_int(rhs, inputs)?;
            Ok(Value::Boolean(a >= b))
        }
        Expr::And(terms) => {
            for t in terms {
                if !eval_bool(t, inputs)? {
                    return Ok(Value::Boolean(false));
                }
            }
            Ok(Value::Boolean(true))
        }
        Expr::If {
            condition,
            then_branch,
            else_branch,
        } => {
            if eval_bool(condition, inputs)? {
                eval_expr(then_branch, inputs)
            } else {
                eval_expr(else_branch, inputs)
            }
        }
        Expr::DecisionTable { rows, default } => {
            for row in rows {
                let mut matched = true;
                for cond in &row.conditions {
                    if !eval_bool(cond, inputs)? {
                        matched = false;
                        break;
                    }
                }
                if matched {
                    return eval_expr(&row.result, inputs);
                }
            }
            match default {
                Some(def) => eval_expr(def, inputs),
                None => Err("no decision_table row matched".to_string()),
            }
        }
        Expr::StateTransition {
            current,
            event,
            transitions,
            invariants,
        } => {
            for (idx, inv) in invariants.iter().enumerate() {
                if !eval_bool(inv, inputs)? {
                    return Err(format!("state invariant {idx} violated"));
                }
            }
            let cur_val = eval_expr(current, inputs)?;
            let ev_val = eval_expr(event, inputs)?;
            for tr in transitions {
                if eval_expr(&tr.from, inputs)? == cur_val
                    && eval_expr(&tr.event, inputs)? == ev_val
                {
                    let guard_ok = match &tr.guard {
                        Some(g) => eval_bool(g, inputs)?,
                        None => true,
                    };
                    if guard_ok {
                        return eval_expr(&tr.to, inputs);
                    }
                }
            }
            Err(format!(
                "no matching state transition for ({cur_val:?}, {ev_val:?})"
            ))
        }
    }
}

fn eval_int(expr: &Expr, inputs: &BTreeMap<String, Value>) -> Result<i64, String> {
    match eval_expr(expr, inputs)? {
        Value::Integer(n) => Ok(n),
        other => Err(format!("expected Integer, got {:?}", other.value_type())),
    }
}

fn eval_bool(expr: &Expr, inputs: &BTreeMap<String, Value>) -> Result<bool, String> {
    match eval_expr(expr, inputs)? {
        Value::Boolean(b) => Ok(b),
        other => Err(format!("expected Boolean, got {:?}", other.value_type())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rule() -> BusinessRule {
        let mut inputs = BTreeMap::new();
        inputs.insert("amount".to_string(), InputType::Integer);
        inputs.insert("vip".to_string(), InputType::Boolean);

        let mut outputs = BTreeMap::new();
        outputs.insert(
            "fee".to_string(),
            Expr::DecisionTable {
                rows: vec![DecisionRow {
                    conditions: vec![
                        Expr::Input("vip".to_string()),
                        Expr::Ge(
                            Box::new(Expr::Input("amount".to_string())),
                            Box::new(Expr::Literal(Value::Integer(10_000))),
                        ),
                    ],
                    result: Expr::BasisPoints {
                        base: Box::new(Expr::Input("amount".to_string())),
                        bps: Box::new(Expr::Literal(Value::Integer(50))),
                        rounding: RoundingMode::HalfUp,
                    },
                }],
                default: Some(Box::new(Expr::BasisPoints {
                    base: Box::new(Expr::Input("amount".to_string())),
                    bps: Box::new(Expr::Literal(Value::Integer(100))),
                    rounding: RoundingMode::RoundDown,
                })),
            },
        );
        outputs.insert(
            "net".to_string(),
            Expr::Subtract(
                Box::new(Expr::Input("amount".to_string())),
                Box::new(Expr::BasisPoints {
                    base: Box::new(Expr::Input("amount".to_string())),
                    bps: Box::new(Expr::Literal(Value::Integer(100))),
                    rounding: RoundingMode::RoundDown,
                }),
            ),
        );

        let mut ex_in = BTreeMap::new();
        ex_in.insert("amount".to_string(), Value::Integer(10_005));
        ex_in.insert("vip".to_string(), Value::Boolean(true));
        let mut ex_out = BTreeMap::new();
        ex_out.insert("fee".to_string(), Value::Integer(50));
        ex_out.insert("net".to_string(), Value::Integer(9_905));

        BusinessRule {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            rule_id: "fee-calc".to_string(),
            version: 1,
            target: "checkout".to_string(),
            ba_version: "1.0".to_string(),
            story_id: "ST-1".to_string(),
            source: "spec".to_string(),
            open_questions: Vec::new(),
            inputs,
            outputs,
            worked_examples: vec![WorkedExample {
                name: "vip_half_up".to_string(),
                inputs: ex_in,
                expected_outputs: ex_out,
            }],
            assertions: vec![
                Assertion {
                    layer: Layer::Api,
                    field: "fee_cents".to_string(),
                    output: "fee".to_string(),
                },
                Assertion {
                    layer: Layer::Sqlite,
                    field: "net_cents".to_string(),
                    output: "net".to_string(),
                },
            ],
        }
    }

    #[test]
    fn validate_hash_evaluate_and_compare_verified() {
        let rule = sample_rule();
        assert!(rule.validate().is_ok());
        let h1 = rule.hash().expect("hash");
        let h2 = rule.hash().expect("hash");
        assert_eq!(h1.len(), 64);
        assert_eq!(h1, h2);

        let mut inputs = BTreeMap::new();
        inputs.insert("amount".to_string(), Value::Integer(10_100));
        inputs.insert("vip".to_string(), Value::Boolean(true));
        let out = evaluate(&rule, &inputs).expect("evaluate");
        assert_eq!(out.get("fee"), Some(&Value::Integer(51)));
        assert_eq!(out.get("net"), Some(&Value::Integer(9_999)));

        let mut observed = BTreeMap::new();
        observed.insert((Layer::Api, "fee_cents".to_string()), Value::Integer(51));
        observed.insert(
            (Layer::Sqlite, "net_cents".to_string()),
            Value::Integer(9_999),
        );
        let cmp = compare(&rule, &out, &observed);
        assert_eq!(cmp.verdict, Verdict::Verified);
        assert_eq!(cmp.details.len(), 2);
    }

    #[test]
    fn state_transition_and_invariant() {
        let mut inputs = BTreeMap::new();
        inputs.insert("state".to_string(), InputType::Text);
        inputs.insert("event".to_string(), InputType::Text);
        inputs.insert("balance".to_string(), InputType::Integer);

        let mut outputs = BTreeMap::new();
        outputs.insert(
            "next_state".to_string(),
            Expr::StateTransition {
                current: Box::new(Expr::Input("state".to_string())),
                event: Box::new(Expr::Input("event".to_string())),
                invariants: vec![Expr::Ge(
                    Box::new(Expr::Input("balance".to_string())),
                    Box::new(Expr::Literal(Value::Integer(0))),
                )],
                transitions: vec![TransitionRule {
                    from: Expr::Literal(Value::Text("Draft".to_string())),
                    event: Expr::Literal(Value::Text("Submit".to_string())),
                    guard: Some(Expr::And(vec![Expr::Ge(
                        Box::new(Expr::Input("balance".to_string())),
                        Box::new(Expr::Literal(Value::Integer(1))),
                    )])),
                    to: Expr::Literal(Value::Text("Submitted".to_string())),
                }],
            },
        );

        let mut ex_in = BTreeMap::new();
        ex_in.insert("state".to_string(), Value::Text("Draft".to_string()));
        ex_in.insert("event".to_string(), Value::Text("Submit".to_string()));
        ex_in.insert("balance".to_string(), Value::Integer(10));
        let mut ex_out = BTreeMap::new();
        ex_out.insert(
            "next_state".to_string(),
            Value::Text("Submitted".to_string()),
        );

        let rule = BusinessRule {
            schema_version: 1,
            rule_id: "wf".to_string(),
            version: 1,
            target: "order".to_string(),
            ba_version: "1.0".to_string(),
            story_id: "ST-2".to_string(),
            source: "spec".to_string(),
            open_questions: Vec::new(),
            inputs,
            outputs,
            worked_examples: vec![WorkedExample {
                name: "draft_to_submitted".to_string(),
                inputs: ex_in,
                expected_outputs: ex_out,
            }],
            assertions: vec![Assertion {
                layer: Layer::DurableJson,
                field: "status".to_string(),
                output: "next_state".to_string(),
            }],
        };

        assert!(rule.validate().is_ok());

        let mut bad_in = BTreeMap::new();
        bad_in.insert("state".to_string(), Value::Text("Draft".to_string()));
        bad_in.insert("event".to_string(), Value::Text("Submit".to_string()));
        bad_in.insert("balance".to_string(), Value::Integer(-1));
        assert!(evaluate(&rule, &bad_in).is_err());
    }

    #[test]
    fn validation_rejects_invalid_rules() {
        let mut r = sample_rule();
        r.schema_version = 99;
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.open_questions.push("TBD?".to_string());
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.assertions.clear();
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.worked_examples.clear();
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.assertions.push(r.assertions[0].clone());
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.outputs.insert(
            "bad".to_string(),
            Expr::Add(
                Box::new(Expr::Input("vip".to_string())),
                Box::new(Expr::Literal(Value::Integer(1))),
            ),
        );
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.outputs
            .insert("undecl".to_string(), Expr::Input("missing".to_string()));
        assert!(r.validate().is_err());

        let mut r = sample_rule();
        r.worked_examples[0]
            .expected_outputs
            .insert("fee".to_string(), Value::Integer(999));
        assert!(r.validate().is_err());
    }

    #[test]
    fn overflow_and_compare_negative_cases() {
        let mut r = sample_rule();
        r.outputs.insert(
            "sum".to_string(),
            Expr::Add(
                Box::new(Expr::Input("amount".to_string())),
                Box::new(Expr::Literal(Value::Integer(i64::MAX))),
            ),
        );
        r.worked_examples[0]
            .inputs
            .insert("amount".to_string(), Value::Integer(0));
        r.worked_examples[0]
            .inputs
            .insert("vip".to_string(), Value::Boolean(false));
        r.worked_examples[0]
            .expected_outputs
            .insert("fee".to_string(), Value::Integer(0));
        r.worked_examples[0]
            .expected_outputs
            .insert("net".to_string(), Value::Integer(0));
        r.worked_examples[0]
            .expected_outputs
            .insert("sum".to_string(), Value::Integer(i64::MAX));
        assert!(r.validate().is_ok());

        let mut overflow_in = BTreeMap::new();
        overflow_in.insert("amount".to_string(), Value::Integer(1));
        overflow_in.insert("vip".to_string(), Value::Boolean(false));
        assert!(evaluate(&r, &overflow_in).is_err());

        let mut expected = BTreeMap::new();
        expected.insert("fee".to_string(), Value::Integer(10));
        expected.insert("net".to_string(), Value::Integer(990));

        // Missing observed field -> UnableToVerify
        let mut obs_missing = BTreeMap::new();
        obs_missing.insert((Layer::Api, "fee_cents".to_string()), Value::Integer(10));
        assert_eq!(
            compare(&r, &expected, &obs_missing).verdict,
            Verdict::UnableToVerify
        );

        // Wrong observed type -> UnableToVerify
        let mut obs_wrong_type = BTreeMap::new();
        obs_wrong_type.insert(
            (Layer::Api, "fee_cents".to_string()),
            Value::Text("10".to_string()),
        );
        obs_wrong_type.insert(
            (Layer::Sqlite, "net_cents".to_string()),
            Value::Integer(990),
        );
        assert_eq!(
            compare(&r, &expected, &obs_wrong_type).verdict,
            Verdict::UnableToVerify
        );

        // Unknown expected output -> UnableToVerify
        let mut bad_expected = expected.clone();
        bad_expected.insert("unknown".to_string(), Value::Integer(1));
        assert_eq!(
            compare(&r, &bad_expected, &obs_wrong_type).verdict,
            Verdict::UnableToVerify
        );

        // Empty assertions -> UnableToVerify
        let mut empty_assert_rule = r.clone();
        empty_assert_rule.assertions.clear();
        assert_eq!(
            compare(&empty_assert_rule, &expected, &obs_wrong_type).verdict,
            Verdict::UnableToVerify
        );
    }
}
