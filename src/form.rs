//! The form in which a real agent answers (§5): one closed shape for each stage. Its schema is made from the types that read
//! the answer, so the two cannot differ.
//!
//! Both CLIs accept only objects with known fields, all of them required. So what is optional may be `null`, and what the
//! engine keeps as a map is a list here.

use crate::artifact::Notes;
use crate::engine::StageResult;
use crate::model::*;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt;

/// What every answer contains. `flags` and `notes` are read by themselves, because they count even if the rest does not.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct Answered<T> {
    #[serde(flatten)]
    answer: T,
    /// Risks that a person has to authorize. Usually none.
    flags: Vec<Flag>,
    /// Optional. The lists may be empty.
    notes: Notes,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Objections {
    /// None if the plan can be carried out as it is.
    objections: Vec<Objection>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Implemented {
    /// What was done, and why in this way.
    pub summary: String,
    /// Every file that was meant to be changed, added or deleted.
    pub files: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reviewed {
    findings: Vec<Raised>,
    /// One for every file that has to be assessed.
    assessments: Vec<Assessed>,
    /// One for every earlier finding that has to be answered, unless it is raised again.
    rechecks: Vec<Rechecked>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Assessed {
    path: String,
    assessment: Assessment,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rechecked {
    finding: FindingId,
    recheck: Recheck,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Answers {
    answers: Vec<AnswerTo>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AnswerTo {
    finding: FindingId,
    answer: Answer,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Rulings {
    rulings: Vec<RulingOn>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RulingOn {
    finding: FindingId,
    ruling: Ruling,
}

/// The stages in which this role has a turn.
pub fn stages(role: &str) -> &'static [Stage] {
    match role {
        "planner" => &[Stage::Plan],
        "plan_checker" => &[Stage::CheckPlan],
        "implementer" => &[Stage::Implement],
        "reviewer" => &[Stage::Review],
        "challenger" => &[Stage::Challenge],
        "arbiter" => &[Stage::ArbitratePlan, Stage::Arbitrate],
        _ => &[],
    }
}

/// The JSON schema of the answer. `null` for a stage without an agent.
pub fn schema(stage: Stage) -> Value {
    fn of<T: JsonSchema>() -> Value {
        let settings = SchemaSettings::draft2020_12().with(|settings| {
            settings.inline_subschemas = true;
            settings.meta_schema = None;
        });
        let schema = settings
            .into_generator()
            .into_root_schema_for::<Answered<T>>();
        let mut schema = schema.to_value();
        restrict(&mut schema);
        schema
    }
    match stage {
        Stage::Plan => of::<Plan>(),
        Stage::CheckPlan => of::<Objections>(),
        Stage::ArbitratePlan => of::<PlanArbitration>(),
        Stage::Implement => of::<Implemented>(),
        Stage::Review => of::<Reviewed>(),
        Stage::Challenge => of::<Answers>(),
        Stage::Arbitrate => of::<Rulings>(),
        _ => Value::Null,
    }
}

/// Leaves only what both CLIs understand. Reading the answer checks the rest.
fn restrict(schema: &mut Value) {
    match schema {
        Value::Array(items) => items.iter_mut().for_each(restrict),
        Value::Object(fields) => {
            if let Some(Value::Object(properties)) = fields.get_mut("properties") {
                // Their names are no keywords.
                properties.values_mut().for_each(restrict);
                let names: Vec<_> = properties.keys().cloned().collect();
                fields.insert("required".into(), json!(names));
                fields.insert("additionalProperties".into(), json!(false));
            }
            for keyword in ["title", "format", "minimum", "maximum", "default"] {
                fields.remove(keyword);
            }
            if let Some(choices) = fields.remove("oneOf") {
                fields.insert("anyOf".into(), choices);
            }
            if let Some(only) = fields.remove("const") {
                fields.insert("enum".into(), json!([only]));
            }
            for keyword in ["anyOf", "items"] {
                fields.get_mut(keyword).into_iter().for_each(restrict);
            }
        }
        _ => {}
    }
}

/// What an implementer says, or the result of any other stage.
pub enum Said {
    Implemented(Implemented),
    Result(StageResult),
}

/// Reads an answer without its flags and notes.
pub fn read(stage: Stage, answer: Value) -> Result<Said, String> {
    fn from<T: DeserializeOwned>(answer: Value) -> Result<T, String> {
        serde_json::from_value(answer).map_err(|e| e.to_string())
    }
    Ok(Said::Result(match stage {
        Stage::Plan => StageResult::Plan(from(answer)?),
        Stage::CheckPlan => StageResult::CheckPlan(from::<Objections>(answer)?.objections),
        Stage::ArbitratePlan => StageResult::ArbitratePlan(from(answer)?),
        Stage::Implement => return Ok(Said::Implemented(from(answer)?)),
        Stage::Review => {
            let review: Reviewed = from(answer)?;
            let assessments = review.assessments.into_iter();
            let rechecks = review.rechecks.into_iter();
            StageResult::Review(Review {
                findings: review.findings,
                assessments: once(assessments.map(|a| (a.path, a.assessment)))?,
                rechecks: once(rechecks.map(|r| (r.finding, r.recheck)))?,
            })
        }
        Stage::Challenge => {
            let answers = from::<Answers>(answer)?.answers.into_iter();
            StageResult::Challenge(once(answers.map(|a| (a.finding, a.answer)))?)
        }
        Stage::Arbitrate => {
            let rulings = from::<Rulings>(answer)?.rulings.into_iter();
            StageResult::Arbitrate(once(rulings.map(|r| (r.finding, r.ruling)))?)
        }
        _ => return Err(format!("no agent answers for `{}`", stage.name())),
    }))
}

/// Two answers to the same question may contradict each other, and neither is the one that counts.
fn once<K: Ord + fmt::Debug, V>(
    answers: impl Iterator<Item = (K, V)>,
) -> Result<BTreeMap<K, V>, String> {
    let mut all = BTreeMap::new();
    for (about, answer) in answers {
        let twice = format!("there are two answers about {about:?}");
        if all.insert(about, answer).is_some() {
            return Err(twice);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGES: [Stage; 7] = [
        Stage::Plan,
        Stage::CheckPlan,
        Stage::ArbitratePlan,
        Stage::Implement,
        Stage::Review,
        Stage::Challenge,
        Stage::Arbitrate,
    ];

    /// An answer that uses everything the schema offers: every field, and in lists one item for each choice.
    fn examples(schema: &Value) -> Vec<Value> {
        if let Some(choices) = schema["anyOf"].as_array() {
            return choices.iter().flat_map(examples).collect();
        }
        if let Some(values) = schema["enum"].as_array() {
            return values.clone();
        }
        let types = match &schema["type"] {
            Value::Array(types) => types.clone(),
            one => vec![one.clone()],
        };
        types
            .iter()
            .flat_map(|kind| match kind.as_str().unwrap() {
                "null" => vec![Value::Null],
                "string" => vec![json!("text")],
                "integer" => vec![json!(7)],
                "boolean" => vec![json!(true)],
                "array" if schema["minItems"] == 2 => vec![json!([1, 2])],
                "array" => vec![Value::Array(examples(&schema["items"]))],
                "object" => {
                    let fields = schema["properties"].as_object().unwrap();
                    let fields: Vec<_> =
                        fields.iter().map(|(name, s)| (name, examples(s))).collect();
                    let count = fields.iter().map(|(_, values)| values.len()).max().unwrap();
                    let nth = |n: usize| {
                        let field = |(name, values): &(&String, Vec<Value>)| {
                            ((*name).clone(), values[n % values.len()].clone())
                        };
                        Value::Object(fields.iter().map(field).collect())
                    };
                    (0..count).map(nth).collect()
                }
                other => panic!("{other}"),
            })
            .collect()
    }

    fn check(schema: &Value) {
        match schema {
            Value::Array(items) => items.iter().for_each(check),
            Value::Object(fields) => {
                for keyword in fields.keys() {
                    let known = [
                        "type",
                        "properties",
                        "required",
                        "additionalProperties",
                        "items",
                        "anyOf",
                        "enum",
                        "description",
                        "minItems",
                        "maxItems",
                    ];
                    assert!(known.contains(&keyword.as_str()), "{keyword}: {schema:#}");
                }
                if let Some(properties) = fields.get("properties") {
                    let properties = properties.as_object().unwrap();
                    let names: Vec<_> = properties.keys().collect();
                    assert_eq!(fields["required"], json!(names));
                    assert_eq!(fields["additionalProperties"], false);
                    properties.values().for_each(check);
                }
                fields.get("items").into_iter().for_each(check);
                fields.get("anyOf").into_iter().for_each(check);
            }
            other => panic!("{other}"),
        }
    }

    #[test]
    fn whatever_a_schema_allows_can_be_read() {
        for stage in STAGES {
            let schema = schema(stage);
            check(&schema);
            assert_eq!(schema["type"], "object");
            for mut answer in examples(&schema) {
                let fields = answer.as_object_mut().unwrap();
                let flags = fields.remove("flags").unwrap();
                let _: Vec<Flag> = serde_json::from_value(flags).unwrap();
                let mut notes = fields.remove("notes").unwrap();
                // The engine counts what it drops. No agent is asked for that.
                assert!(notes.get("dropped").is_none());
                notes["dropped"] = json!(0);
                let _: Notes = serde_json::from_value(notes).unwrap();
                // An example has one item for each choice, all of them about the same finding.
                for list in ["rechecks", "assessments", "answers", "rulings"] {
                    if stage != Stage::ArbitratePlan
                        && let Some(Value::Array(items)) = fields.get_mut(list)
                    {
                        for (number, item) in items.iter_mut().enumerate() {
                            match item.get("path") {
                                Some(_) => item["path"] = json!(number.to_string()),
                                None => item["finding"] = json!(number),
                            }
                        }
                    }
                }
                if let Err(e) = read(stage, answer.clone()) {
                    panic!("{stage:?}: {e}: {answer:#}");
                }
                // Nothing that is not in the schema is accepted silently.
                answer["more"] = json!(1);
                assert!(
                    stage == Stage::Plan
                        || stage == Stage::ArbitratePlan
                        || read(stage, answer).is_err()
                );
            }
        }
        assert!(schema(Stage::Test).is_null());
    }

    #[test]
    fn two_answers_about_the_same_are_none() {
        let recheck = json!({ "finding": 1, "recheck": { "Holds": { "evidence": [] } } });
        let review = |rechecks| json!({ "findings": [], "assessments": [], "rechecks": rechecks });
        assert!(read(Stage::Review, review(vec![recheck.clone()])).is_ok());
        let error = read(Stage::Review, review(vec![recheck.clone(), recheck])).err();
        assert_eq!(error.unwrap(), "there are two answers about FindingId(1)");
    }
}
