use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_SAFE_FLOAT: f64 = 9_007_199_254_740_991.0;
const MAX_OBSERVED_STEPS: usize = 4096;
pub(crate) const POSITIVE: Rule = Rule::Integer { positive: true };
#[derive(Clone, Copy)]
pub(crate) struct Field {
    name: &'static str,
    rule: Rule,
    required: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Pattern {
    pub(crate) text: &'static str,
    pub(crate) regex: &'static LazyLock<Regex>,
    pub(crate) format: Option<&'static str>,
}

#[derive(Clone, Copy)]
pub(crate) enum Rule {
    Pattern(Pattern),
    Enum(&'static [&'static str]),
    Integer { positive: bool },
    Boolean,
    Steps,
    Object(&'static [Field]),
}

impl Field {
    pub(crate) const fn required(name: &'static str, rule: Rule) -> Self {
        Self {
            name,
            rule,
            required: true,
        }
    }

    pub(crate) const fn optional(name: &'static str, rule: Rule) -> Self {
        Self {
            name,
            rule,
            required: false,
        }
    }

    pub(crate) const fn as_optional(self) -> Self {
        Self {
            required: false,
            ..self
        }
    }
}

pub(crate) fn input_schema(fields: &'static [Field]) -> Value {
    let mut schema = Rule::Object(fields).schema();
    schema["$schema"] = json!("https://json-schema.org/draft/2020-12/schema");
    schema
}

pub(crate) fn validate(fields: &'static [Field], args: Option<&Value>) -> Result<Value, String> {
    let mut issues = Vec::new();
    let normalized = Rule::Object(fields).normalize(
        &Value::Null,
        args.and_then(Value::as_object),
        "",
        &mut issues,
    );
    if issues.is_empty() {
        Ok(normalized)
    } else {
        Err(issues.join(", "))
    }
}

impl Rule {
    fn schema(self) -> Value {
        match self {
            Self::Pattern(pattern) => {
                let mut schema = json!({"type": "string", "pattern": pattern.text});
                if let Some(format) = pattern.format {
                    schema["format"] = json!(format);
                }
                schema
            }
            Self::Boolean => json!({"type": "boolean"}),
            Self::Enum(options) => json!({"type": "string", "enum": options}),
            Self::Integer { positive } => {
                let minimum = if positive {
                    "exclusiveMinimum"
                } else {
                    "minimum"
                };
                json!({"type": "integer", (minimum): 0, "maximum": MAX_SAFE_INTEGER})
            }
            Self::Steps => {
                json!({"type": "array", "maxItems": MAX_OBSERVED_STEPS, "items": POSITIVE.schema()})
            }
            Self::Object(fields) => json!({
                "type": "object",
                "properties": fields.iter().map(|field| (field.name.to_owned(), field.rule.schema())).collect::<Map<_, _>>(),
                "required": fields.iter().filter(|field| field.required).map(|field| field.name).collect::<Vec<_>>(),
            }),
        }
    }

    fn check(self, value: Option<&Value>, path: &str, issues: &mut Vec<String>) -> Value {
        let invalid_type = |expected| {
            format!(
                "{path}: Invalid input: expected {expected}, received {}",
                value_type(value)
            )
        };
        match self {
            Self::Pattern(pattern) => match value.and_then(Value::as_str) {
                Some(text) if pattern.regex.is_match(text) => return json!(text),
                Some(_) if pattern.format.is_some() => issues.push(format!("{path}: Invalid UUID")),
                Some(_) => issues.push(format!(
                    "{path}: Invalid string: must match pattern /{}/",
                    pattern.text
                )),
                None => issues.push(invalid_type("string")),
            },
            Self::Boolean => {
                if let Some(flag) = value.and_then(Value::as_bool) {
                    return json!(flag);
                }
                issues.push(invalid_type("boolean"));
            }
            Self::Enum(options) => {
                if let Some(text) = value
                    .and_then(Value::as_str)
                    .filter(|text| options.contains(text))
                {
                    return json!(text);
                }
                issues.push(format!(
                    "{path}: Invalid option: expected one of \"{}\"",
                    options.join("\"|\"")
                ));
            }
            Self::Integer { positive } => match value.and_then(Value::as_f64) {
                Some(number) if number.fract() != 0.0 => issues.push(invalid_type("int")),
                Some(number) if number > MAX_SAFE_FLOAT || number < -MAX_SAFE_FLOAT => {
                    let limit = if number.is_sign_negative() {
                        ">=-9007199254740991"
                    } else {
                        "<=9007199254740991"
                    };
                    let direction = if number.is_sign_negative() {
                        "small"
                    } else {
                        "big"
                    };
                    issues.push(format!(
                        "{path}: Too {direction}: expected int to be {limit}"
                    ));
                }
                Some(number) if number < 0.0 || (positive && number == 0.0) => {
                    let limit = if positive { ">0" } else { ">=0" };
                    issues.push(format!("{path}: Too small: expected number to be {limit}"));
                }
                Some(number) => {
                    // The wire uses JS numbers, and JSON.stringify writes integral floats as integers.
                    let integer: Option<u64> = value
                        .and_then(Value::as_u64)
                        .or_else(|| number.abs().to_string().parse().ok());
                    return json!(integer);
                }
                None => issues.push(invalid_type("number")),
            },
            Self::Steps => {
                if let Some(values) = value.and_then(Value::as_array) {
                    if values.len() > MAX_OBSERVED_STEPS {
                        issues.push(format!(
                            "{path}: Too big: expected array to have <={MAX_OBSERVED_STEPS} items"
                        ));
                    }
                    return Value::Array(
                        values
                            .iter()
                            .enumerate()
                            .map(|(index, value)| {
                                if value
                                    .as_u64()
                                    .is_some_and(|n| (1..=MAX_SAFE_INTEGER).contains(&n))
                                {
                                    return value.clone();
                                }
                                POSITIVE.check(Some(value), &format!("{path}.{index}"), issues)
                            })
                            .collect(),
                    );
                }
                issues.push(invalid_type("array"));
            }
            Self::Object(_) => {
                let object = value.and_then(Value::as_object);
                if object.is_some() {
                    return self.normalize(value.unwrap_or(&Value::Null), object, path, issues);
                }
                issues.push(invalid_type("object"));
            }
        }
        Value::Null
    }

    fn normalize(
        self,
        value: &Value,
        object: Option<&Map<String, Value>>,
        path: &str,
        issues: &mut Vec<String>,
    ) -> Value {
        let Self::Object(fields) = self else {
            return value.clone();
        };
        let entries = fields.iter().filter_map(|field| {
            let value = object.and_then(|map| map.get(field.name));
            if value.is_none() && !field.required {
                return None;
            }
            let field_path = if path.is_empty() {
                field.name.to_owned()
            } else {
                format!("{path}.{}", field.name)
            };
            Some((
                field.name.to_owned(),
                field.rule.check(value, &field_path, issues),
            ))
        });
        Value::Object(entries.collect())
    }
}

pub(crate) const fn value_type(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}
