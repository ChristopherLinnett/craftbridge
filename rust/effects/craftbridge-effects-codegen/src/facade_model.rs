//! The facade model: the surface as a facade is planned from it, written out as JSON.
//!
//! `cargo xtask generate` writes this file to
//! `rust/effects/craftbridge-effects-codegen/generated/facade-model.json`. That path is the contract for
//! whoever reads it: a generator for a language this crate holds no emitter of builds its facade from the
//! file there, instead of reading EffectCraft's registry and deciding names for itself. The model is what
//! [`crate::facade::plan`] decides at the pinned revision — every namespace and the names it gives, every
//! method and parameter with its type, enum and words, and every sentence the facades write — with what
//! [`crate::facade`] fixes for every facade alike, the type the SDK defines for a key and the member a
//! namespace's type keeps its engine by, plus what the surface marks each command: `journal`, whether
//! the engine's batch takes its step (`inBatch`), and whether it acts in the active composition whatever
//! `comp` names (`ignoresComp`). It carries as well the surface's lists of what an app calls beside the
//! commands: the plugin's methods, the tools an app can call and the doors. What the Swift and Kotlin
//! emitters are given of the commands and what this file holds of them are one decision of
//! [`crate::facade::plan`], so they cannot disagree; a test weighs the file against that same plan and
//! against what the emitters write.
//!
//! The shape is the one `plan/contracts/facade-model.schema.json` describes, written in code here and
//! nowhere else, as [`crate::model`] does for the surface file: what the schema requires is required of
//! the text and named when it is missing, and what it leaves optional is absent rather than written null.
//! JSON holds no comment, so — like the surface file — the file carries no `@generated` notice. Unlike the
//! surface file, it names its shape, [`SCHEMA_VERSION`]: its reader is built in another repository, from
//! a commit of its own, and a JSON reader passes over a key it does not know, so a shape it was not written
//! for would be read wrong without a word; the number lets it refuse that shape by name. The surface file
//! names none, since this crate reads every surface it is given, an earlier pin's too, through the
//! defaults of the keys a file lacks.

use crate::facade::{
    ENGINE, EXTRA, EXTRA_DOC, EnumCase, EnumType, FROM_WORD_DOC, Method, Namespace, Param, REFERENCE_FORMS, REFERENCE_FORMS_PIN, RETURNS_DOC,
    RUN_ONLY_STEP_RETURNS_DOC, Reading, ReferenceForm, STEP_DOC, STEP_RETURNS_DOC, STEP_TYPE, Shadow, Shape, THROWS_DOC, WORD_DOC, sdk_type, shadows_of_name,
};
use crate::model::{Alias, Door, Key, Surface};
use crate::types::KeyType;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The codegen's subcommand that writes this file, as each emitter's module owns its one name for `run`.
pub(crate) const COMMAND: &str = "facade-model";

/// The file this module writes, beside the surface file it plans: one generator run reads the surface
/// once and writes both, and one gate check weighs both against the same regeneration.
pub(crate) const FILE: &str = "facade-model.json";

/// The shape the file is written in, which the schema fixes. A change a reader of the file would read
/// otherwise — a key added, renamed or dropped, or one coming to mean something else — raises it, here
/// and in the schema, so a reader built for an earlier shape refuses the file by this number. A word added
/// to a list the schema closes, such as the key types, leaves it as it is: a reader meets a word it does
/// not know where it reads that list, and can refuse it by name there.
pub(crate) const SCHEMA_VERSION: u32 = 6;

/// Whether `surface` is of the pin the reference forms were read at ([`REFERENCE_FORMS_PIN`]), refused naming
/// both when it is not: the model would otherwise say how an engine reads a reference that the engine it names
/// does not. A pin spelt shorter, as the schema allows (8 to 40 hexadecimal characters), is the same commit when
/// it starts the full one; a longer text is no commit and is refused.
pub(crate) fn check_pin(surface: &Surface) -> Result<(), String> {
    let (pin, read) = (surface.pin.as_str(), REFERENCE_FORMS_PIN);
    if pin.len() >= 8 && read.starts_with(pin) {
        return Ok(());
    }
    Err(format!(
        "the surface is of EffectCraft `{pin}`, but the reference forms were read at `{read}`: read the engine's resolvers at the new pin and update them first"
    ))
}

/// The model's text: `namespaces`, the plan of `surface`'s commands, in the shape the schema describes —
/// pretty-printed, objects with their keys in sorted order, ending in one newline, exactly as
/// [`crate::model::Surface::render`] writes the surface. `namespaces` is what [`crate::facade::plan`]
/// answers and what the emitters' file builders take, so a test hands one plan to this and to them and
/// weighs the two against each other.
pub(crate) fn render(surface: &Surface, namespaces: &[Namespace]) -> Result<String, String> {
    let value = serde_json::to_value(FacadeModel::of(surface, namespaces)).map_err(|error| format!("cannot write the facade model as JSON: {error}"))?;
    let mut text = serde_json::to_string_pretty(&value).map_err(|error| format!("cannot write the facade model as JSON: {error}"))?;
    text.push('\n');
    Ok(text)
}

/// The whole model of one pinned engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FacadeModel {
    schema_version: u32,
    app: String,
    engine_version: String,
    pin: String,
    /// The member every namespace's type keeps its engine by ([`ENGINE`]).
    engine: String,
    extra: String,
    extra_doc: String,
    returns_doc: String,
    throws_doc: String,
    word_doc: String,
    from_word_doc: String,
    /// The type the SDKs define for a step of `run` or `engine.batch`: every method's `step` constructs one,
    /// with the method's own `params` and the same `extra`.
    step_type: String,
    step_doc: String,
    /// What a method's step returns, and so where it goes: `stepReturnsDoc` where the batch takes the step
    /// (`inBatch`), `runOnlyStepReturnsDoc` where it refuses it.
    step_returns_doc: String,
    run_only_step_returns_doc: String,
    /// The type the SDK defines for a key, by the name of the key's type, for each key type it defines one
    /// for ([`sdk_type`]); a key of any other type is passed as the language's own boolean, number or
    /// string, as its enum type, or, a `refList`, as the language's own list of the type named for `ref`.
    sdk_types: BTreeMap<String, String>,
    /// The forms an `ItemReference` is written in and how the engine reads each for each kind of item
    /// ([`REFERENCE_FORMS`]).
    reference_forms: Vec<ModelReferenceForm>,
    namespaces: Vec<ModelNamespace>,
    /// The methods of the plugin's table, which the generic doors (`request`, `request_with_progress`)
    /// answer, for a caller that writes its calls to them from the model.
    methods: Vec<TableMethod>,
    /// The requests with keys that a call other than the generic doors takes, as the surface lists them: none
    /// is a method, so a generator writes no `request` of their names.
    doors: Vec<Door>,
    /// The MCP tools an app can call, each with whether a call can change the document, so a caller
    /// lists the reads and re-reads the document after any other.
    tools: Vec<ModelTool>,
}

/// One method of the plugin's table, as the surface describes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TableMethod {
    name: String,
    progress: bool,
    changes_document: bool,
    keys: Vec<Key>,
}

/// One MCP tool an app can call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelTool {
    name: String,
    changes_document: bool,
}

/// One form of an item reference, as [`ReferenceForm`] decides it: `readings` hold one entry for each kind
/// of item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelReferenceForm {
    form: String,
    doc: String,
    writings: Vec<ModelWriting>,
    readings: Vec<ModelReading>,
}

/// One reading, as [`Reading`] decides it, with the forms the engine reads before a name when it is the name
/// form's reading of a kind ([`shadows_of_name`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelReading {
    #[serde(flatten)]
    reading: Reading,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shadowed_by: Vec<Shadow>,
}

/// One way to write a form of reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelWriting {
    shape: Shape,
    text: String,
}

/// One command namespace, as [`Namespace`] decides it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelNamespace {
    path: String,
    type_name: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    doc: String,
    methods: Vec<ModelMethod>,
    enums: Vec<ModelEnum>,
}

/// One command, as [`Method`] decides it. `journal` is the surface's mark of whether the engine records
/// the command in its journal, the steps it writes out as a replay script; the model writes it because a
/// generated facade of another language has no other way to say which commands the engine journals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelMethod {
    id: String,
    name: String,
    /// The name of the constructor of the command's step, whose parameters are `params` and `extra`.
    step: String,
    /// Whether the engine's batch takes the step, as the surface's `refusedInBatch` words it: a step it
    /// refuses goes in `run` alone.
    #[serde(rename = "inBatch")]
    in_batch: bool,
    summary: String,
    detail: String,
    journal: bool,
    /// Whether the command acts in the active composition whatever `comp` names, as the surface's mark of
    /// the same name words it.
    #[serde(rename = "ignoresComp")]
    ignores_comp: bool,
    params: Vec<ModelParam>,
}

/// One parameter, as [`Param`] decides it. A key's type is written with the name
/// [`crate::types::KeyType::name`] gives it, the one the surface file uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelParam {
    key: String,
    name: String,
    required: bool,
    #[serde(rename = "type")]
    key_type: String,
    #[serde(default, rename = "enumName", skip_serializing_if = "Option::is_none")]
    enum_name: Option<String>,
    doc: String,
}

/// The type of an enum key, as [`EnumType`] decides it: `command` is the id of the command whose key it
/// types.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelEnum {
    name: String,
    command: String,
    key: String,
    doc: String,
    cases: Vec<ModelCase>,
    /// The spellings the engine's text states beside the words, each with the word it stands for: a
    /// generator offers the words and passes an alias on as written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<Alias>,
}

/// One value of an enum key, as [`EnumCase`] decides it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct ModelCase {
    name: String,
    value: String,
    doc: String,
}

impl FacadeModel {
    /// The model of `surface`, planned into `namespaces`. Every sentence and name the facades write once for
    /// every method or namespace is written here once for the whole model, from the same constants.
    fn of(surface: &Surface, namespaces: &[Namespace]) -> Self {
        FacadeModel {
            schema_version: SCHEMA_VERSION,
            app: surface.app.clone(),
            engine_version: surface.engine_version.clone(),
            pin: surface.pin.clone(),
            engine: ENGINE.to_string(),
            extra: EXTRA.to_string(),
            extra_doc: EXTRA_DOC.to_string(),
            returns_doc: RETURNS_DOC.to_string(),
            throws_doc: THROWS_DOC.to_string(),
            word_doc: WORD_DOC.to_string(),
            from_word_doc: FROM_WORD_DOC.to_string(),
            step_type: STEP_TYPE.to_string(),
            step_doc: STEP_DOC.to_string(),
            step_returns_doc: STEP_RETURNS_DOC.to_string(),
            run_only_step_returns_doc: RUN_ONLY_STEP_RETURNS_DOC.to_string(),
            sdk_types: KeyType::EVERY.iter().filter_map(|key_type| sdk_type(key_type).map(|name| (key_type.name().to_string(), name.to_string()))).collect(),
            reference_forms: REFERENCE_FORMS.iter().map(ModelReferenceForm::of).collect(),
            namespaces: namespaces.iter().map(ModelNamespace::of).collect(),
            methods: surface
                .methods
                .iter()
                .map(|method| TableMethod {
                    name: method.name.clone(),
                    progress: method.progress,
                    changes_document: method.changes_document,
                    keys: method.keys.clone(),
                })
                .collect(),
            doors: surface.doors.clone(),
            tools: surface
                .tools
                .iter()
                .filter(|tool| tool.callable())
                .map(|tool| ModelTool { name: tool.name.clone(), changes_document: tool.changes_document })
                .collect(),
        }
    }
}

impl ModelReferenceForm {
    fn of(form: &ReferenceForm) -> Self {
        ModelReferenceForm {
            form: form.word.to_string(),
            doc: form.doc.to_string(),
            writings: form.writings.iter().map(|writing| ModelWriting { shape: writing.shape, text: writing.text.to_string() }).collect(),
            readings: form
                .readings
                .iter()
                .map(|reading| ModelReading { reading: *reading, shadowed_by: if form.word == "name" { shadows_of_name(reading.item) } else { Vec::new() } })
                .collect(),
        }
    }
}

impl ModelNamespace {
    fn of(namespace: &Namespace) -> Self {
        ModelNamespace {
            path: namespace.path.clone(),
            type_name: namespace.type_name.clone(),
            name: namespace.name.clone(),
            parent: namespace.parent.clone(),
            doc: namespace.doc.clone(),
            methods: namespace.methods.iter().map(ModelMethod::of).collect(),
            enums: namespace.enums.iter().map(ModelEnum::of).collect(),
        }
    }
}

impl ModelMethod {
    fn of(method: &Method) -> Self {
        ModelMethod {
            id: method.id.clone(),
            name: method.name.clone(),
            step: method.step.clone(),
            in_batch: method.in_batch,
            summary: method.summary.clone(),
            detail: method.detail.clone(),
            journal: method.journal,
            ignores_comp: method.ignores_comp,
            params: method.params.iter().map(ModelParam::of).collect(),
        }
    }
}

impl ModelParam {
    fn of(param: &Param) -> Self {
        ModelParam {
            key: param.key.clone(),
            name: param.name.clone(),
            required: param.required,
            key_type: param.key_type.name().to_string(),
            enum_name: param.enum_name.clone(),
            doc: param.doc.clone(),
        }
    }
}

impl ModelEnum {
    fn of(each: &EnumType) -> Self {
        ModelEnum {
            name: each.name.clone(),
            command: each.id.clone(),
            key: each.key.clone(),
            doc: each.doc.clone(),
            cases: each.cases.iter().map(ModelCase::of).collect(),
            aliases: each.aliases.clone(),
        }
    }
}

impl ModelCase {
    fn of(case: &EnumCase) -> Self {
        ModelCase { name: case.name.clone(), value: case.value.clone(), doc: case.doc.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, Key, Method, Tool};
    use crate::probe::{Finding, Probe, Verdict};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    /// A surface with one enum key, one reference, a namespace below another, and both marks of
    /// journalling, which is what these tests weigh the file against.
    fn fixture() -> Surface {
        let motion_blur = Command::of(
            "layer.mask.motionBlur",
            "Motion Blur.",
            vec![Key::typed("mode", false, &KeyType::Enum(vec!["sameAsLayer".to_string(), "None".to_string()]), "mode?: sameAsLayer (alias asLayer)|None")],
        );
        Surface::of(
            vec![
                Command::of(
                    "layer.newText",
                    "New Text.",
                    vec![Key::typed("text", true, &KeyType::Str, "The text."), Key::typed("effect", false, &KeyType::Ref, "")],
                ),
                Command { journal: false, ..motion_blur },
            ],
            vec![Tool::of("get_state", json!({"type": "object"}))],
        )
        .with_methods(vec![Method { name: "props".to_string(), progress: false, changes_document: false, keys: listed_keys() }])
        .with_doors(vec![Door { name: "frame".to_string(), call: "frame".to_string(), changes_document: false, keys: listed_keys() }])
    }

    /// Keys that write, between them, every field a key of a method or a door has.
    fn listed_keys() -> Vec<Key> {
        vec![Key::typed("layer", false, &KeyType::Ref, ""), Key::typed("mode", false, &KeyType::Enum(vec!["a".to_string()]), "mode?: a (alias b)")]
    }

    fn model_of(surface: &Surface) -> FacadeModel {
        FacadeModel::of(surface, &crate::facade::plan(&surface.commands).unwrap())
    }

    fn read(text: &str) -> FacadeModel {
        serde_json::from_str(text).unwrap()
    }

    /// The model's shape, which [`SCHEMA_VERSION`] names, as the schema lists it: at each level of the file,
    /// where the first object of that level stands in a model's text, the keys the schema requires there and
    /// the ones it lets a file leave out. A change to any of these lists is a change of shape, which raises
    /// the version, in the schema as here.
    const SHAPE: [(&[&str], &[&str], &[&str]); 15] = [
        (
            &[],
            &[
                "schemaVersion",
                "app",
                "engineVersion",
                "pin",
                "engine",
                "extra",
                "extraDoc",
                "returnsDoc",
                "throwsDoc",
                "wordDoc",
                "fromWordDoc",
                "stepType",
                "stepDoc",
                "stepReturnsDoc",
                "runOnlyStepReturnsDoc",
                "sdkTypes",
                "referenceForms",
                "namespaces",
                "methods",
                "doors",
                "tools",
            ],
            &[],
        ),
        (&["methods", "0"], &["name", "progress", "changesDocument", "keys"], &[]),
        (&["methods", "0", "keys", "0"], &["name", "required", "type"], &["values", "doc", "aliases"]),
        (&["doors", "0"], &["name", "call", "changesDocument", "keys"], &[]),
        (&["doors", "0", "keys", "0"], &["name", "required", "type"], &["values", "doc", "aliases"]),
        (&["tools", "0"], &["name", "changesDocument"], &[]),
        (&["referenceForms", "0"], &["form", "doc", "writings", "readings"], &[]),
        (&["referenceForms", "0", "writings", "0"], &["shape", "text"], &[]),
        (&["referenceForms", "0", "readings", "0"], &["item", "reads"], &["otherwise", "shadowedBy"]),
        (&["namespaces", "0"], &["path", "typeName", "name", "doc", "methods", "enums"], &["parent"]),
        (&["namespaces", "0", "methods", "0"], &["id", "name", "step", "inBatch", "summary", "detail", "journal", "ignoresComp", "params"], &[]),
        (&["namespaces", "0", "methods", "0", "params", "0"], &["key", "name", "required", "type", "doc"], &["enumName"]),
        (&["namespaces", "0", "enums", "0"], &["name", "command", "key", "doc", "cases"], &["aliases"]),
        (&["namespaces", "0", "enums", "0", "aliases", "0"], &["name", "of"], &[]),
        (&["namespaces", "0", "enums", "0", "cases", "0"], &["name", "value", "doc"], &[]),
    ];

    /// Every object of `value` at the level `path` leads to, an index standing for every item of its array.
    fn every<'a>(value: &'a Value, path: &[&str]) -> Vec<&'a Value> {
        path.iter().fold(vec![value], |nodes, step| {
            nodes
                .into_iter()
                .flat_map(|node| match step.parse::<usize>() {
                    Ok(_) => node.as_array().map(|items| items.iter().collect::<Vec<_>>()).unwrap_or_default(),
                    Err(_) => node.get(*step).into_iter().collect(),
                })
                .collect()
        })
    }

    /// The file holds exactly the shape its version names: every key at every level is one the schema
    /// lists there, and every key it lists there is written, the optional ones for the fixture's namespace
    /// below another and its enum key. A key the serialiser adds, drops or renames fails here, beside the
    /// version such a change raises.
    #[test]
    fn the_file_holds_exactly_the_shape_its_schema_version_names() {
        assert_eq!(SCHEMA_VERSION, 6, "SHAPE is the shape of version 6: a change of shape raises the version, here and in the schema");
        let surface = fixture();
        let value: Value = serde_json::from_str(&render(&surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap()).unwrap();
        for (path, required, optional) in SHAPE {
            let held: BTreeSet<&str> =
                every(&value, path).into_iter().filter_map(Value::as_object).flat_map(|object| object.keys().map(String::as_str)).collect();
            let listed: BTreeSet<&str> = required.iter().chain(optional).copied().collect();
            assert_eq!(held, listed, "the keys written at {path:?} are not the ones the schema lists there");
        }
    }

    /// [`SHAPE`] and [`SCHEMA_VERSION`] are the schema's own: at each level the schema requires the keys the
    /// list says and describes no others, and its `schemaVersion` is the number the code writes, so the
    /// list, the number and the file the plan holds cannot name different shapes.
    #[test]
    fn the_schema_the_plan_holds_lists_the_shape_and_the_version_the_code_writes() {
        let schema = crate::types::plan_schema("facade-model.schema.json");
        assert_eq!(schema["properties"]["schemaVersion"]["const"].as_u64(), Some(u64::from(SCHEMA_VERSION)));
        // A level the schema describes once for several places is read where their `$ref` points.
        fn resolved<'a>(schema: &'a Value, node: &'a Value) -> &'a Value {
            node["$ref"].as_str().map_or(node, |at| schema.pointer(at.trim_start_matches('#')).unwrap())
        }
        for (path, required, optional) in SHAPE {
            let level = path.iter().fold(&schema, |node, step| {
                let next = match step.parse::<usize>() {
                    Ok(_) => &node["items"],
                    Err(_) => &node["properties"][*step],
                };
                resolved(&schema, next)
            });
            let keys = |names: &Value| -> BTreeSet<String> { names.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
            let described: BTreeSet<String> = level["properties"].as_object().unwrap().keys().cloned().collect();
            assert_eq!(keys(&level["required"]), required.iter().map(|key| key.to_string()).collect::<BTreeSet<_>>(), "required at {path:?}");
            assert_eq!(described, required.iter().chain(optional).map(|key| key.to_string()).collect::<BTreeSet<_>>(), "described at {path:?}");
        }
    }

    /// The reference forms are one pin's: that pin, in the full spelling or a prefix the schema allows, is
    /// accepted, and any other, or one too short to name a commit, is refused with both pins in the words.
    #[test]
    fn a_surface_is_taken_only_at_the_pin_the_reference_forms_were_read_at() {
        let at = |pin: &str| check_pin(&Surface { pin: pin.to_string(), ..fixture() });
        assert_eq!(at(REFERENCE_FORMS_PIN), Ok(()));
        let start = |letters: usize| REFERENCE_FORMS_PIN.chars().take(letters).collect::<String>();
        assert_eq!(at(&start(12)), Ok(()));
        let longer = format!("{REFERENCE_FORMS_PIN}0");
        for other in ["665bfac0b339", "0123abcd", start(4).as_str(), longer.as_str()] {
            let error = at(other).unwrap_err();
            assert!(error.contains(&format!("`{other}`")) && error.contains(REFERENCE_FORMS_PIN), "{error}");
        }
    }

    #[test]
    fn the_model_is_written_with_its_keys_sorted_and_read_back_whole() {
        let surface = fixture();
        let namespaces = crate::facade::plan(&surface.commands).unwrap();
        let text = render(&surface, &namespaces).unwrap();
        assert!(text.starts_with("{\n  \"app\": \"effectcraft\",\n  \"doors\": ["), "{text}");
        assert!(text.contains("\n  \"engine\": \"engine\",\n  \"engineVersion\""), "{text}");
        assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
        for (before, after) in [("\"detail\"", "\"id\""), ("\"id\"", "\"journal\""), ("\"journal\"", "\"params\""), ("\"params\"", "\"summary\"")] {
            assert!(text.find(before) < text.find(after), "{before} sorts before {after}: {text}");
        }
        assert!(!text.contains(": null"), "a key a namespace or parameter has not is absent, not null: {text}");
        assert_eq!(read(&text), model_of(&surface));
    }

    #[test]
    fn the_shared_sentences_and_names_are_written_once_for_the_whole_model() {
        let model = model_of(&fixture());
        assert_eq!(
            (
                model.schema_version,
                model.app.as_str(),
                model.engine.as_str(),
                model.extra.as_str(),
                model.extra_doc.as_str(),
                model.returns_doc.as_str(),
                model.throws_doc.as_str(),
                model.word_doc.as_str(),
                model.from_word_doc.as_str()
            ),
            (SCHEMA_VERSION, "effectcraft", ENGINE, EXTRA, EXTRA_DOC, RETURNS_DOC, THROWS_DOC, WORD_DOC, FROM_WORD_DOC)
        );
    }

    /// The model names the type each facade passes a key as: a key of every type, planned once, is passed by
    /// the Swift and the Kotlin facade alike as the type the model names for its key type, and a key of a
    /// type the model names none for is one a language passes as its own boolean, number or string, as
    /// the enum type the model names for that key, or, a list of references, as its own list of the type the
    /// model names for `ref`. A facade generated from the model types each key so.
    #[test]
    fn every_key_the_sdk_types_is_passed_as_the_type_the_model_names_in_both_facades() {
        let keys = KeyType::EVERY
            .iter()
            .map(|key_type| {
                let key_type = if matches!(key_type, KeyType::Enum(_)) { KeyType::Enum(vec!["on".to_string()]) } else { key_type.clone() };
                Key::of(&format!("{}Key", key_type.name()), false, key_type)
            })
            .collect();
        let surface = Surface::of(vec![Command::of("a.every", "Every.", keys)], vec![]);
        let namespaces = crate::facade::plan(&surface.commands).unwrap();
        let model = FacadeModel::of(&surface, &namespaces);
        let swift: String = crate::swift::files(&namespaces).into_iter().map(|(_, text)| text).collect();
        let kotlin: String = crate::kotlin::files(&namespaces).into_iter().map(|(_, text)| text).collect();
        let params = &namespaces.first().unwrap().methods.first().unwrap().params;
        assert_eq!(params.len(), KeyType::EVERY.len(), "a key of every type");
        for param in params {
            match model.sdk_types.get(param.key_type.name()) {
                Some(sdk) => {
                    assert!(swift.contains(&format!("        {}: {sdk}? = nil,\n", param.name)), "the Swift facade passes `{}` as {sdk}:\n{swift}", param.key);
                    assert!(
                        kotlin.contains(&format!("        {}: {sdk}? = null,\n", param.name)),
                        "the Kotlin facade passes `{}` as {sdk}:\n{kotlin}",
                        param.key
                    );
                }
                None if param.key_type == KeyType::RefList => {
                    let element = model.sdk_types.get(KeyType::Ref.name()).expect("the model names the type of one reference");
                    assert!(
                        swift.contains(&format!("        {}: [{element}]? = nil,\n", param.name)),
                        "the Swift facade passes `{}` as [{element}]:\n{swift}",
                        param.key
                    );
                    assert!(
                        kotlin.contains(&format!("        {}: List<{element}>? = null,\n", param.name)),
                        "the Kotlin facade passes `{}` as List<{element}>:\n{kotlin}",
                        param.key
                    );
                }
                None => assert!(
                    matches!(param.key_type, KeyType::Bool | KeyType::Number | KeyType::Str | KeyType::Enum(_)),
                    "the model names no type for `{}`, a key no language passes as a type of its own",
                    param.key
                ),
            }
        }
        assert!(model.sdk_types.keys().all(|name| params.iter().any(|param| param.key_type.name() == name)), "{:?}", model.sdk_types);
    }

    /// `layer.select`'s `layers` at the pin is a list of references in the model, as in the surface it is
    /// planned from: the engine reads the key as one reference or an array of them (`select` in
    /// `cmd/layer/select.rs`, through `resolve_layers_skipping` in `cmd/params.rs`), and a list of one names
    /// one layer, so every facade takes the list.
    #[test]
    fn layer_select_takes_its_layers_as_a_list_of_references_at_the_pin() {
        let surface = &crate::surface::pinned().0;
        let model = read(&render(surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap());
        let layers = model
            .namespaces
            .iter()
            .flat_map(|namespace| &namespace.methods)
            .filter(|method| method.id == "layer.select")
            .flat_map(|method| &method.params)
            .find(|param| param.key == "layers")
            .expect("`layer.select` takes `layers` at the pin");
        assert_eq!((layers.key_type.as_str(), layers.required), (KeyType::RefList.name(), true));
    }

    #[test]
    fn the_written_model_carries_every_field_the_schema_requires() {
        let text = render(&fixture(), &crate::facade::plan(&fixture().commands).unwrap()).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (value["schemaVersion"].as_u64(), value["engine"].as_str(), value["sdkTypes"]["json"].as_str()),
            (Some(u64::from(SCHEMA_VERSION)), Some(ENGINE), sdk_type(&KeyType::Json)),
            "the file names its shape, the member that keeps the engine and the SDK's types: {text}"
        );
        let namespaces = value["namespaces"].as_array().unwrap();
        let mask = namespaces.iter().find(|namespace| namespace["path"] == "layer.mask").expect("the planned namespaces are in the file");
        assert_eq!(mask["parent"], "LayerCommands", "a namespace below another says which");
        let method = mask["methods"].as_array().unwrap().first().unwrap();
        assert_eq!(
            (method["id"].as_str(), method["name"].as_str(), method["journal"].as_bool()),
            (Some("layer.mask.motionBlur"), Some("motionBlur"), Some(false))
        );
        assert!(method.get("summary").is_some() && method.get("detail").is_some(), "every method is documented: {text}");
        let param = method["params"].as_array().unwrap().first().unwrap();
        assert_eq!(
            (param["key"].as_str(), param["type"].as_str(), param["enumName"].as_str(), param["required"].as_bool()),
            (Some("mode"), Some("enum"), Some("MotionBlurMode"), Some(false))
        );
        let each = mask["enums"].as_array().unwrap().first().unwrap();
        assert_eq!(
            (each["name"].as_str(), each["command"].as_str(), each["key"].as_str()),
            (Some("MotionBlurMode"), Some("layer.mask.motionBlur"), Some("mode"))
        );
        let case = each["cases"].as_array().unwrap().get(1).unwrap();
        assert_eq!((case["name"].as_str(), case["value"].as_str()), (Some("none"), Some("None")), "the value keeps the engine's spelling");
        assert!(
            namespaces.iter().find(|namespace| namespace["path"] == "layer").unwrap().get("parent").is_none(),
            "a namespace the engine holds names no parent"
        );
    }

    /// The schema's `required` at every level ([`SHAPE`]), on a model text as small as the schema lets one
    /// be: what it requires is required of the text, named when missing, and what it leaves optional reads
    /// without it.
    #[test]
    fn what_the_schema_requires_is_required_and_what_it_leaves_optional_defaults() {
        let minimal = r#"{"schemaVersion":6,"app":"effectcraft","engineVersion":"1","pin":"0123abcd","engine":"engine","extra":"extra","extraDoc":"d","returnsDoc":"d","throwsDoc":"d","wordDoc":"d","fromWordDoc":"d","stepType":"S","stepDoc":"d","stepReturnsDoc":"d","runOnlyStepReturnsDoc":"d","sdkTypes":{},
"methods":[{"name":"props","progress":false,"changesDocument":false,"keys":[{"name":"layer","required":false,"type":"ref"}]}],
"doors":[{"name":"frame","call":"frame","changesDocument":false,"keys":[{"name":"scale","required":false,"type":"number"}]}],"tools":[{"name":"get_state","changesDocument":false}],
"referenceForms":[{"form":"number","doc":"d","writings":[{"shape":"number","text":"t"}],"readings":[{"item":"layer","reads":"id"}]}],
"namespaces":[{"path":"layer","typeName":"LayerCommands","name":"layer","doc":"d","methods":[{"id":"l.n","name":"newText","step":"newTextStep","inBatch":true,"summary":"s","detail":"d","journal":true,"ignoresComp":false,
"params":[{"key":"k","name":"k","required":false,"type":"bool","doc":""}]}],
"enums":[{"name":"E","command":"l.n","key":"k","doc":"d","cases":[{"name":"on","value":"on","doc":""}],"aliases":[{"name":"yes","of":"on"}]}]}]}"#;
        let read: FacadeModel = serde_json::from_str(minimal).unwrap();
        assert_eq!(read.namespaces.first().unwrap().parent, None, "a namespace the engine holds has no parent");
        assert_eq!(
            read.namespaces.first().unwrap().methods.first().unwrap().params.first().unwrap().enum_name,
            None,
            "a key that is no enum names no enum type"
        );
        let missing = |text: &str, path: &[&str], key: &str| -> String {
            let mut value: Value = serde_json::from_str(text).unwrap();
            let mut node = &mut value;
            for step in path {
                node = match step.parse::<usize>() {
                    Ok(index) => &mut node[index],
                    Err(_) => &mut node[step],
                };
            }
            node.as_object_mut().unwrap().remove(key);
            serde_json::from_str::<FacadeModel>(&value.to_string()).unwrap_err().to_string()
        };
        for (path, required, _) in SHAPE {
            for key in required {
                let error = missing(minimal, path, key);
                assert!(error.contains(key), "{path:?} with no {key}: {error}");
            }
        }
    }

    /// How the pinned engine reads each form of reference for each kind of item, as the rendered file says
    /// it: written out here by hand from the engine's resolvers (`comp_id` and `resolve_layer` in
    /// `cmd/params.rs`, `current` in `cmd/track.rs`, `find_fx` in `cmd/effect.rs`, `mask_index` in
    /// `cmd/mask.rs`), so a reading the table changes fails here by form and kind. The engine itself is
    /// asked the same in `tests/reference_forms.rs`.
    #[test]
    fn the_file_says_how_each_kind_of_item_reads_each_form_of_reference() {
        let value: Value = serde_json::from_str(&render(&fixture(), &crate::facade::plan(&fixture().commands).unwrap()).unwrap()).unwrap();
        let forms = value["referenceForms"].as_array().unwrap();
        assert_eq!(forms.iter().map(|form| form["form"].as_str().unwrap()).collect::<Vec<_>>(), ["number", "place", "name", "id"]);
        let writings = |form: usize| -> Vec<(&str, &str)> {
            forms[form]["writings"].as_array().unwrap().iter().map(|writing| (writing["shape"].as_str().unwrap(), writing["text"].as_str().unwrap())).collect()
        };
        assert_eq!(writings(0), [("number", "the id")]);
        assert_eq!(writings(1).iter().map(|(shape, _)| *shape).collect::<Vec<_>>(), ["string", "number", "string"]);
        assert_eq!(writings(1).first().map(|(_, text)| *text), Some("\"#\" followed by the place"));
        assert_eq!(writings(2), [("string", "the name's text")]);
        assert_eq!(writings(3).iter().map(|(shape, _)| *shape).collect::<Vec<_>>(), ["string", "string"]);
        assert_eq!(writings(3).first().map(|(_, text)| *text), Some("\"@\" followed by the id"));
        let read = |form: usize, item: &str| -> (Option<&str>, Option<&str>) {
            let reading = forms[form]["readings"].as_array().unwrap().iter().find(|reading| reading["item"] == item).expect("a reading for every kind");
            (reading["reads"].as_str(), reading["otherwise"].as_str())
        };
        let table = [
            ("composition", [("id", None), ("name", None), ("name", Some("number")), ("name", None)]),
            ("layer", [("id", Some("place")), ("place", None), ("name", Some("number")), ("id", None)]),
            ("tracker", [("id", Some("place")), ("place", None), ("name", None), ("name", None)]),
            ("effect", [("id", Some("place")), ("nameOrMatchName", None), ("nameOrMatchName", None), ("id", None)]),
            ("mask", [("id", Some("place")), ("name", None), ("name", None), ("id", None)]),
        ];
        for (item, forms_read) in table {
            for (form, (reads, otherwise)) in forms_read.into_iter().enumerate() {
                assert_eq!(read(form, item), (Some(reads), otherwise), "form {form} of a {item}");
            }
        }
        assert!(forms.iter().all(|form| form["readings"].as_array().unwrap().len() == table.len()), "one reading for each kind of item");
        // What the engine reads before a name is recorded in the name form's readings and in no other form's.
        let shadowed = |form: usize, item: &str| -> Vec<String> {
            let reading = forms[form]["readings"].as_array().unwrap().iter().find(|reading| reading["item"] == item).unwrap();
            reading["shadowedBy"].as_array().into_iter().flatten().map(|word| word.as_str().unwrap().to_string()).collect()
        };
        for (item, words) in [("composition", vec![]), ("layer", vec!["place", "id"]), ("tracker", vec!["place"]), ("effect", vec!["id"]), ("mask", vec!["id"])]
        {
            assert_eq!(shadowed(2, item), words, "the name form's reading of a {item}");
            assert!([0, 1, 3].iter().all(|form| shadowed(*form, item).is_empty()), "only the name form records it, for a {item}");
        }
    }

    /// The acceptance that the model, the Swift facade and the Kotlin facade are one decision: the model is
    /// rendered from the same `facade::plan` value the emitters are handed, and every namespace, method,
    /// parameter, enum and case of it stands in the file once, with the names as the plan gave them — and
    /// every method once in each emitter's text, so none is missing from either side of the comparison.
    #[test]
    fn the_model_is_the_one_plan_the_emitters_are_given() {
        let commands = crate::surface::pinned().0.commands.clone();
        let namespaces = crate::facade::plan(&commands).unwrap();
        let surface = Surface::of(commands, vec![]);
        let model = read(&render(&surface, &namespaces).unwrap());
        assert_eq!(model.namespaces.len(), namespaces.len(), "one entry per planned namespace");
        let swift = crate::swift::files(&namespaces);
        let kotlin = crate::kotlin::files(&namespaces);
        assert_eq!((swift.len(), kotlin.len()), (namespaces.len(), namespaces.len()), "one file per namespace, as the model has one entry");
        let swift_text: String = swift.iter().map(|(_, file)| file.as_str()).collect();
        let kotlin_text: String = kotlin.iter().map(|(_, file)| file.as_str()).collect();
        let mut methods = 0;
        for (planned, written) in namespaces.iter().zip(&model.namespaces) {
            assert_eq!(
                (written.path.as_str(), written.type_name.as_str(), written.name.as_str(), written.parent.as_deref(), written.doc.as_str()),
                (planned.path.as_str(), planned.type_name.as_str(), planned.name.as_str(), planned.parent.as_deref(), planned.doc.as_str()),
                "namespace `{}`",
                planned.path
            );
            assert!(swift.iter().any(|(name, _)| *name == format!("{}.swift", planned.type_name)), "no Swift file named for `{}`", planned.type_name);
            assert!(kotlin.iter().any(|(name, _)| *name == format!("{}.kt", planned.type_name)), "no Kotlin file named for `{}`", planned.type_name);
            assert_eq!(written.methods.len(), planned.methods.len(), "namespace `{}` lost or gained a method", planned.path);
            for (method, written_method) in planned.methods.iter().zip(&written.methods) {
                assert_eq!(
                    (
                        written_method.id.as_str(),
                        written_method.name.as_str(),
                        written_method.step.as_str(),
                        written_method.in_batch,
                        written_method.summary.as_str(),
                        written_method.detail.as_str(),
                        written_method.journal,
                        written_method.ignores_comp
                    ),
                    (
                        method.id.as_str(),
                        method.name.as_str(),
                        method.step.as_str(),
                        method.in_batch,
                        method.summary.as_str(),
                        method.detail.as_str(),
                        method.journal,
                        method.ignores_comp
                    ),
                    "method `{}`",
                    method.id
                );
                assert_eq!(written_method.params.len(), method.params.len(), "method `{}` lost or gained a parameter", method.id);
                for (param, written_param) in method.params.iter().zip(&written_method.params) {
                    assert_eq!(
                        (
                            written_param.key.as_str(),
                            written_param.name.as_str(),
                            written_param.required,
                            written_param.key_type.as_str(),
                            written_param.enum_name.as_deref(),
                            written_param.doc.as_str()
                        ),
                        (param.key.as_str(), param.name.as_str(), param.required, param.key_type.name(), param.enum_name.as_deref(), param.doc.as_str()),
                        "key `{}` of `{}`",
                        param.key,
                        method.id
                    );
                }
                methods += 1;
                let call = format!("            \"{}\",\n", method.id);
                assert_eq!(swift_text.matches(&call).count(), 2, "`{}` is typed in the Swift facade by its call and its step", method.id);
                assert_eq!(kotlin_text.matches(&call).count(), 2, "`{}` is typed in the Kotlin facade by its call and its step", method.id);
            }
            assert_eq!(written.enums.len(), planned.enums.len(), "namespace `{}` lost or gained an enum", planned.path);
            for (each, written_enum) in planned.enums.iter().zip(&written.enums) {
                assert_eq!(
                    (written_enum.name.as_str(), written_enum.command.as_str(), written_enum.key.as_str(), written_enum.doc.as_str()),
                    (each.name.as_str(), each.id.as_str(), each.key.as_str(), each.doc.as_str()),
                    "enum `{}`",
                    each.name
                );
                assert_eq!(written_enum.cases.len(), each.cases.len(), "enum `{}` lost or gained a case", each.name);
                for (case, written_case) in each.cases.iter().zip(&written_enum.cases) {
                    assert_eq!(
                        (written_case.name.as_str(), written_case.value.as_str(), written_case.doc.as_str()),
                        (case.name.as_str(), case.value.as_str(), case.doc.as_str()),
                        "case `{}` of enum `{}`",
                        case.name,
                        each.name
                    );
                }
            }
        }
        assert_eq!(
            methods,
            crate::facade::callable_at_the_pin(),
            "the model's methods are exactly the commands an app can call, each typed once by each emitter"
        );
    }

    /// Each mark the model repeats from the surface — whether the engine journals the command, whether its
    /// batch takes the command's step, and whether it acts in the active composition whatever `comp` names —
    /// says what the surface says, for every method at the pin, and the pin marks some methods each way, or
    /// the comparison weighs nothing.
    #[test]
    fn every_method_in_the_model_says_what_the_surface_marks_it() {
        let surface = &crate::surface::pinned().0;
        let model = model_of(surface);
        let (mut journalled, mut in_batch, mut marked, mut methods) = (0, 0, 0, 0);
        for namespace in &model.namespaces {
            for method in &namespace.methods {
                methods += 1;
                let command = surface
                    .commands
                    .iter()
                    .find(|command| command.id == method.id)
                    .unwrap_or_else(|| panic!("`{}` is in the model but no command of the surface", method.id));
                assert_eq!(method.journal, command.journal, "`{}` is journalled differently by the model and the surface", method.id);
                assert_eq!(method.in_batch, !command.refused_in_batch, "the model and the surface differ on whether the batch takes `{}`", method.id);
                assert_eq!(method.ignores_comp, command.ignores_comp, "the model and the surface differ on whether `{}` ignores `comp`", method.id);
                journalled += usize::from(method.journal);
                in_batch += usize::from(method.in_batch);
                marked += usize::from(method.ignores_comp);
            }
        }
        assert!(
            journalled > 0 && journalled < methods,
            "the surface at the pin marks some commands journalled and some not, or this test weighs nothing: {journalled} of {methods}"
        );
        assert!(
            in_batch > 0 && in_batch < methods,
            "the batch at the pin takes some steps and refuses some, or this test weighs nothing: {in_batch} of {methods}"
        );
        assert!(marked > 0 && marked < methods, "the pin marks some methods and not others, or this test weighs nothing: {marked} of {methods}");
    }

    /// The model carries the methods and the marks the surface holds, so a caller generates its calls to
    /// the generic doors and its list of reads from the model alone: every method with its keys and
    /// marks, and every tool an app can call with its mark.
    #[test]
    fn the_model_carries_the_surfaces_methods_and_marks() {
        let surface = crate::surface::pinned().0.clone();
        let model = read(&render(&surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap());
        assert_eq!(model.methods.len(), 19);
        for (written, method) in model.methods.iter().zip(&surface.methods) {
            assert_eq!(
                (written.name.as_str(), written.progress, written.changes_document, &written.keys),
                (method.name.as_str(), method.progress, method.changes_document, &method.keys)
            );
        }
        let callable: Vec<&str> = surface.tools.iter().filter(|tool| tool.callable()).map(|tool| tool.name.as_str()).collect();
        assert_eq!(model.tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>(), callable, "the tools an app can call, none it cannot");
        for (written, tool) in model.tools.iter().zip(surface.tools.iter().filter(|tool| tool.callable())) {
            assert_eq!(written.changes_document, tool.changes_document, "`{}`", tool.name);
        }
        let reads: Vec<&str> = model.tools.iter().filter(|tool| !tool.changes_document).map(|tool| tool.name.as_str()).collect();
        for name in ["get_state", "get_project", "get_comp", "get_layer", "get_property"] {
            assert!(reads.contains(&name), "`{name}` is in the model's reads: {reads:?}");
        }
    }

    /// The model carries the doors of the surface it is planned from, whole, in the plan made here and in the
    /// generated files alike: the frame's with the keys of its request, and a template's frame's with the
    /// template it cannot do without.
    #[test]
    fn both_models_carry_each_door_of_their_surface_with_its_keys() {
        for (surface, model) in both_models() {
            assert_eq!(model.doors, surface.doors);
            let key = |door: &str, key: &str| {
                let door = model.doors.iter().find(|each| each.name == door).unwrap();
                door.keys.iter().find(|each| each.name == key).map(|key| (key.key_type.clone(), key.required))
            };
            assert_eq!(key("frame", "maxSide"), Some(("number".to_string(), false)));
            assert_eq!(key("template.frame", "template"), Some(("string".to_string(), true)));
        }
    }

    /// An enum the engine's text states aliases for carries them, each with its canonical word, and one whose
    /// text states none carries none: a generator offers the words and passes an alias on as written.
    #[test]
    fn an_enum_carries_the_aliases_the_engines_text_states() {
        let surface = crate::surface::pinned().0.clone();
        let model = read(&render(&surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap());
        let enums: Vec<(&str, &str, &[Alias])> = model
            .namespaces
            .iter()
            .flat_map(|namespace| namespace.enums.iter())
            .filter(|each| !each.aliases.is_empty())
            .map(|each| (each.command.as_str(), each.key.as_str(), each.aliases.as_slice()))
            .collect();
        let commands: Vec<(&str, &str)> = enums.iter().map(|(command, key, _)| (*command, *key)).collect();
        assert_eq!(commands, [("camera.dolly", "mode"), ("camera.orbit", "mode"), ("camera.pan", "mode")]);
        assert_eq!(
            enums.first().map(|(.., aliases)| aliases.to_vec()),
            Some(vec![Alias { name: "toCameraTarget".to_string(), of: "toCameraPoi".to_string() }])
        );
    }

    #[test]
    fn the_same_surface_writes_the_same_bytes_twice() {
        let surface = &crate::surface::pinned().0;
        let once = render(surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap();
        let twice = render(surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn names_are_written_as_the_facade_decided_them_before_any_language_escapes_them() {
        let surface = Surface::of(
            vec![
                Command::of("layer.default", "Default.", vec![Key::typed("in", false, &KeyType::Str, "")]),
                Command::of("layer.none", "None.", vec![Key::typed("mode", false, &KeyType::Enum(vec!["None".to_string()]), "")]),
            ],
            vec![],
        );
        let text = render(&surface, &crate::facade::plan(&surface.commands).unwrap()).unwrap();
        assert!(text.contains("\"name\": \"default\""), "the method keeps the name the facade gave it: {text}");
        assert!(text.contains("\"name\": \"in\""), "the parameter keeps the name the facade gave it: {text}");
        assert!(text.contains("\"name\": \"none\""), "the enum case keeps the name the facade gave it: {text}");
        assert!(
            !text.contains(": \"`"),
            "no name is written escaped; the engine's own sentences hold backticks, but a language escapes a reserved word itself when it writes one: {text}"
        );
    }

    #[test]
    fn a_key_typed_by_an_enum_names_its_type_and_the_types_are_the_ones_the_schema_allows() {
        let model = model_of(&fixture());
        let mask = model.namespaces.iter().find(|namespace| namespace.path == "layer.mask").unwrap();
        let param = mask.methods.first().unwrap().params.first().unwrap();
        assert_eq!(
            (param.key_type.as_str(), param.enum_name.as_deref()),
            ("enum", Some("MotionBlurMode")),
            "a key's type is the name the surface file spells it by"
        );
        let types: Vec<&str> = model
            .namespaces
            .iter()
            .flat_map(|namespace| namespace.methods.iter())
            .flat_map(|method| method.params.iter().map(|param| param.key_type.as_str()))
            .collect();
        for used in ["enum", "string", "ref"] {
            assert!(types.contains(&used), "the fixture types a key {used}: {types:?}");
        }
        for each in mask.enums.iter().flat_map(|each| each.cases.iter()) {
            assert!(!each.name.is_empty() && !each.value.is_empty(), "every case has its name and the engine's value");
        }
    }

    /// A command the probe reads as acting in the active composition whatever `comp` names, at the pin.
    const MARKED: &str = "keys.move";

    /// The pin's surface and facade model twice: as this build plans them, and as `cargo xtask generate`
    /// wrote them, each read by its own reader. A check of both models weighs each of the four.
    fn both_models() -> [(Surface, FacadeModel); 2] {
        let surface = crate::surface::pinned().0.clone();
        let planned = model_of(&surface);
        let generated = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated");
        let text = |file: &str| std::fs::read_to_string(generated.join(file)).unwrap();
        [(surface, planned), (Surface::parse(&text(crate::surface::FILE)).unwrap(), read(&text(FILE)))]
    }

    /// The command `id` of a surface and its method in a model.
    fn command_and_method<'a>(surface: &'a Surface, model: &'a FacadeModel, id: &str) -> (&'a Command, &'a ModelMethod) {
        let command = surface.commands.iter().find(|command| command.id == id).unwrap_or_else(|| panic!("no command `{id}`"));
        let method = model.namespaces.iter().flat_map(|namespace| &namespace.methods).find(|method| method.id == id);
        (command, method.unwrap_or_else(|| panic!("no method `{id}`")))
    }

    /// The type of the key `name` of the command `id` in a surface, and of its method's parameter in a model.
    fn key_types<'a>(surface: &'a Surface, model: &'a FacadeModel, id: &str, name: &str) -> (Option<&'a str>, Option<&'a str>) {
        let (command, method) = command_and_method(surface, model, id);
        let key = command.keys.iter().find(|key| key.name == name).map(|key| key.key_type.as_str());
        (key, method.params.iter().find(|param| param.key == name).map(|param| param.key_type.as_str()))
    }

    /// `layer.timing` and `prop.get` act in the composition `comp` names, which their `params` texts do not
    /// name, so both models list `comp` for each as a reference; and so do the commands that set a value, a
    /// key and its ease, move or remove an effect, move a layer and edit a text, which the probe reads only
    /// once it gives them every key they require and names the session's second layer.
    #[test]
    fn the_commands_that_act_in_the_composition_comp_names_list_it_as_a_reference_in_both_models() {
        let widened = ["prop.set", "keys.set", "keys.setEase", "effect.reorder", "effect.remove", "layer.arrange", "layer.setText"];
        for (surface, model) in both_models() {
            for id in ["layer.timing", "prop.get"].into_iter().chain(widened) {
                assert_eq!(key_types(&surface, &model, id, "comp"), (Some("ref"), Some("ref")), "`comp` of `{id}` in the surface and in the facade model");
            }
        }
    }

    #[test]
    fn a_command_that_acts_in_the_active_composition_whatever_comp_names_is_marked_in_both_models() {
        for (surface, model) in both_models() {
            let (command, method) = command_and_method(&surface, &model, MARKED);
            assert_eq!((command.ignores_comp, method.ignores_comp), (true, true), "`{MARKED}` in the surface and in the facade model");
        }
    }

    /// The pin's probe with every command undecided where it acts and whether it folds, each key read as
    /// the probe read it: a surface built from it lists the keys each `params` text names, typed as the probe
    /// read them, and nothing the verdicts add.
    fn verdicts_undecided(probe: &Probe) -> Probe {
        probe.keeping(|read, unread| Finding { keys: read.keys, ..unread })
    }

    /// `edit.splitLayer` and `layer.newText` select the layer they make, and `effect.apply` the effect it
    /// applies, in the active composition whichever composition `comp` names, while they make it in the one
    /// `comp` names, so the probe reads each undecided at the pin, its editor state read apart from its
    /// project, and an undecided command keeps the keys its `params` text names: what both models hold of it
    /// is what a build with every command undecided holds, no `comp` among its keys and no mark, its keys
    /// typed as the probe read the command reading them. At a pin where the engine selects what a command
    /// makes in the composition it makes it in, the probe reads each named and `comp` joins its keys with no
    /// change here.
    #[test]
    fn a_command_undecided_at_the_pin_keeps_just_the_keys_its_text_names_in_both_models() {
        let (_, probe) = crate::surface::pinned();
        let undecided = crate::surface::build(crate::surface::TEST_PIN, &verdicts_undecided(probe), crate::surface::committed_reads()).unwrap();
        let state = |read: &str| Verdict::Undecided(format!("its answer and project read named, its editor state {read}"));
        for (id, why) in [("edit.splitLayer", state("active")), ("layer.newText", state("active")), ("effect.apply", state("no verdict"))] {
            let finding = probe.findings.iter().find(|finding| finding.id == id).unwrap();
            assert_eq!(finding.verdict, why, "the probe reads `{id}` undecided for its selection");
            let text = undecided.commands.iter().find(|command| command.id == id).unwrap();
            for (surface, model) in both_models() {
                let (command, method) = command_and_method(&surface, &model, id);
                assert_eq!(command, text, "`{id}` keeps the keys its `params` text names, with no `comp` and no mark");
                assert!(!method.ignores_comp && method.params.iter().all(|param| param.key != "comp"), "`{id}`'s method holds no mark and no `comp` parameter");
            }
        }
    }

    /// The keys the issue names, each of which its `params` text names with no forms, are read by the probe
    /// as the engine resolves them, a layer or a list of layers through its layer resolver and a composition
    /// through its composition resolver, and typed so in both models: a reference, or a list of references.
    #[test]
    fn the_keys_the_engine_resolves_as_references_are_typed_so_in_both_models() {
        let read =
            [("layer.tree", "layer", "ref"), ("layer.tree", "comp", "ref"), ("edit.splitLayer", "layers", "refList"), ("layer.timing", "layers", "refList")];
        for (surface, model) in both_models() {
            for (id, name, typed) in read {
                assert_eq!(key_types(&surface, &model, id, name), (Some(typed), Some(typed)), "`{name}` of `{id}` in the surface and in the facade model");
            }
        }
    }

    /// `comp.vr.setView` reads `comp` as an environment's composition, by its id alone, and the probe's
    /// session holds no environment, so every send fails alike: the key stays JSON in both models, and the
    /// report names it with that reason.
    #[test]
    fn a_key_the_probe_reads_otherwise_stays_json_in_both_models_and_the_report_names_it() {
        const ID_ONLY: &str = "comp.vr.setView";
        for (surface, model) in both_models() {
            let types = key_types(&surface, &model, ID_ONLY, "comp");
            assert_eq!(types, (Some("json"), Some("json")), "`comp` of `{ID_ONLY}` in the surface and in the facade model");
        }
        let report = crate::surface::pinned().1.report();
        let named = format!("  {ID_ONLY} `comp`: it fails alike whatever the key names: ");
        assert!(report.lines().any(|line| line.starts_with(&named)), "the report names `{ID_ONLY}`'s `comp` with its reason:\n{report}");
    }

    /// `keys.select` refuses a `comp` naming a composition that is not the active one, so it neither accepts
    /// the key and ignores it nor acts in the named composition: the probe leaves it undecided and it
    /// carries no mark, in the surface or in the facade model. The engine's own refusal is what tells a
    /// caller that names another composition to open it first.
    #[test]
    fn the_command_that_refuses_a_comp_naming_an_inactive_composition_carries_no_mark_in_both_models() {
        const REFUSES_COMP: &str = "keys.select";
        for (surface, model) in both_models() {
            let (command, method) = command_and_method(&surface, &model, REFUSES_COMP);
            assert!(!command.ignores_comp && !method.ignores_comp, "`{REFUSES_COMP}` carries no mark in the surface nor in the facade model");
        }
    }

    /// What `list`, one command's keys or one method's parameters, and `mark`, its `ignoresComp`, hold
    /// beyond `kept`, the keys of the same command built with no verdict, each taken out of it: the names
    /// of the keys past those, and the mark's name when it is set.
    fn taken<T>(list: &mut Vec<T>, kept: usize, mark: &mut bool, name: fn(T) -> String) -> Vec<String> {
        let mut added: Vec<String> = list.split_off(kept.min(list.len())).into_iter().map(name).collect();
        added.extend(std::mem::take(mark).then(|| "ignoresComp".to_string()));
        added
    }

    /// The probe's verdicts only add to both models. The pin's surface and model are built with them and
    /// with every command undecided, which lists the keys each `params` text names and marks nothing, as
    /// both models did before they took the verdicts, each key typed as the probe read it in both; with the
    /// first's added keys and marks taken out, the two are equal, so every key, parameter and field the
    /// second holds stands in the first unchanged and in its place, the text's `merge` keys among them. What
    /// was taken out is `comp` and `merge` keys after the text's and `ignoresComp` marks set, each somewhere
    /// at the pin, or this test weighs nothing.
    #[test]
    fn the_probes_verdicts_only_add_keys_and_marks_to_both_models() {
        let (surface, probe) = crate::surface::pinned();
        let undecided = crate::surface::build(crate::surface::TEST_PIN, &verdicts_undecided(probe), crate::surface::committed_reads()).unwrap();
        assert!(undecided.commands.iter().any(|command| command.keys.iter().any(|key| key.name == "merge")), "no `params` text names `merge`");
        let every = BTreeSet::from(["comp", "ignoresComp", "merge"].map(String::from));
        let mut stripped = surface.clone();
        let mut added = BTreeSet::new();
        for (command, was) in stripped.commands.iter_mut().zip(&undecided.commands) {
            added.extend(taken(&mut command.keys, was.keys.len(), &mut command.ignores_comp, |key| key.name));
        }
        assert_eq!((&stripped, &added), (&undecided, &every), "the surface holds what it held, and adds these");
        let (mut stripped, undecided) = (model_of(surface), model_of(&undecided));
        let mut added = BTreeSet::new();
        for (namespace, was) in stripped.namespaces.iter_mut().zip(&undecided.namespaces) {
            for (method, was) in namespace.methods.iter_mut().zip(&was.methods) {
                added.extend(taken(&mut method.params, was.params.len(), &mut method.ignores_comp, |param| param.key));
            }
        }
        assert_eq!((&stripped, &added), (&undecided, &every), "the facade model holds what it held, and adds these");
    }
}
