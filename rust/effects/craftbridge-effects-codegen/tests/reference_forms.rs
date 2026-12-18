//! The reference forms the facade model lists, asked of the pinned engine itself: for each kind of item, a
//! session holds three items that differ in id, place and name, and every form is written as the model says
//! it is written and read back through a command of the engine that resolves a reference of that kind.
//! What the engine answers must be what the model's reading for that form and kind says, so a reading the
//! model gets wrong, or one the engine changes at a new pin, fails here by form and kind.

use effectcraft_engine::Session;
use serde_json::{Value, json};

/// One item of a scene: the three ways a reference can name it, and an effect's match name.
struct Item {
    id: u64,
    place: u64,
    name: String,
    match_name: Option<&'static str>,
}

/// A session holding three items of one kind, in the order of their places. The kinds that have a place
/// have ids that are no place, so a reading as an id and one as a place name different items.
struct Scene {
    session: Session,
    kind: &'static str,
    host: u64,
    items: Vec<Item>,
}

fn run(session: &mut Session, command: &str, params: Value) -> Value {
    session.execute(command, params).unwrap_or_else(|error| panic!("{command}: {error}"))
}

fn id_of<I: serde_json::value::Index + std::fmt::Display>(answer: &Value, key: I) -> u64 {
    answer[&key].as_u64().unwrap_or_else(|| panic!("no {key} in {answer}"))
}

fn items_of(ids: &[u64], names: &[&str], match_names: [Option<&'static str>; 3], first_place: u64) -> Vec<Item> {
    (0..3).map(|k| Item { id: ids[k], place: first_place + k as u64, name: names[k].to_string(), match_name: match_names[k] }).collect()
}

/// The scene of one kind of item. A layer is added above the ones before it, so its place counts from the
/// last one added; the others are placed in the order they were made.
fn scene(kind: &'static str) -> Scene {
    let mut session = Session::default();
    let comps: Vec<u64> = ["Alpha", "Beta", "Gamma"]
        .map(|name| id_of(&run(&mut session, "comp.new", json!({"name": name, "width": 64, "height": 64, "duration": 4})), "comp"))
        .to_vec();
    let host = id_of(&run(&mut session, "layer.newSolid", json!({"name": "Host"})), "layer");
    let (ids, names, match_names, host_layer): (Vec<u64>, [&str; 3], [Option<&'static str>; 3], u64) = match kind {
        "composition" => (comps.clone(), ["Alpha", "Beta", "Gamma"], [None; 3], host),
        "layer" => {
            let mut ids: Vec<u64> = ["Alpha", "Beta", "Gamma"].map(|name| id_of(&run(&mut session, "layer.newSolid", json!({"name": name})), "layer")).to_vec();
            ids.reverse();
            (ids, ["Gamma", "Beta", "Alpha"], [None; 3], host)
        }
        "tracker" => {
            let ids = (0..3).map(|_| id_of(&run(&mut session, "track.new", json!({"layer": host})), "tracker")).collect();
            (ids, ["Tracker 1", "Tracker 2", "Tracker 3"], [None; 3], host)
        }
        "effect" => {
            let ids = ["Gaussian Blur", "Tint", "Invert"]
                .map(|name| id_of(&run(&mut session, "effect.apply", json!({"effect": name, "layers": [host]}))["effects"], 0))
                .to_vec();
            (ids, ["Gaussian Blur", "Tint", "Invert"], [Some("ec.blur.gaussian"), Some("ec.color.tint"), Some("ec.channel.invert")], host)
        }
        "mask" => {
            let ids = (0..3)
                .map(|_| id_of(&run(&mut session, "mask.new", json!({"layer": host, "vertices": [[0, 0], [10, 0], [10, 10]], "closed": true})), "mask"))
                .collect();
            (ids, ["Mask 1", "Mask 2", "Mask 3"], [None; 3], host)
        }
        other => panic!("the model lists a kind of item this test has no scene for: {other}"),
    };
    // A composition has no place: a number that is no id stands for the place a caller might write for it.
    let items = items_of(&ids, &names, match_names, if kind == "composition" { 1000 } else { 1 });
    if kind != "composition" {
        assert!(items.iter().all(|item| item.id > 3), "{kind}: an id that is a place would let a reading as one stand for the other");
    }
    Scene { session, kind, host: host_layer, items }
}

impl Scene {
    /// The id of the item the engine takes `reference` to name, `None` where it refuses the reference. Each
    /// command is one that answers the item it resolved and refuses a reference that names none.
    fn resolve(&mut self, reference: &Value) -> Option<u64> {
        let host = self.host;
        let (command, params, key) = match self.kind {
            "composition" => ("comp.info", json!({"comp": reference}), "id"),
            "layer" => ("layer.tree", json!({"layer": reference, "depth": 0}), "id"),
            "tracker" => ("track.select", json!({"layer": host, "tracker": reference}), "tracker"),
            "effect" => ("effect.warning", json!({"layer": host, "effect": reference}), "effect"),
            "mask" => ("mask.featherPoint.add", json!({"layer": host, "mask": reference, "segment": 0}), "mask"),
            other => panic!("no command resolves a {other}"),
        };
        self.session.execute(command, params).ok().and_then(|answer| answer[key].as_u64())
    }
}

fn model() -> Value {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join("facade-model.json");
    serde_json::from_str(&std::fs::read_to_string(file).expect("the facade model is committed")).expect("the facade model is JSON")
}

/// What the model's reading of `item` says in `form`, as the pair (`reads`, `otherwise`).
fn reading(model: &Value, form: &str, item: &str) -> (String, Option<String>) {
    let form = model["referenceForms"].as_array().unwrap().iter().find(|each| each["form"] == form).unwrap();
    let reading = form["readings"].as_array().unwrap().iter().find(|each| each["item"] == item).unwrap_or_else(|| panic!("no reading of a {item}"));
    (reading["reads"].as_str().unwrap().to_string(), reading["otherwise"].as_str().map(str::to_string))
}

/// The references one writing of one form gives for `item`, each with the id the model's readings say the
/// engine takes it to name: `reads` is the form's reading, `number` the number form's, which a number, and
/// a name of digits, falls to.
fn written(form: &str, writing: usize, item: &Item, reads: &(String, Option<String>), number: &(String, Option<String>)) -> Vec<(Value, Option<u64>)> {
    let place_is_read = number.1.as_deref() == Some("place");
    let named = |is: bool| is.then_some(item.id);
    match (form, writing) {
        ("number", 0) => {
            assert_eq!(reads.0, "id");
            vec![(json!(item.id), Some(item.id)), (json!(item.place), named(reads.1.as_deref() == Some("place")))]
        }
        ("place", 0) => vec![(json!(format!("#{}", item.place)), named(reads.0 == "place"))],
        ("place", 1) => vec![(json!(item.place), named(place_is_read))],
        ("name", 0) => {
            let digits_fall_to_number = reads.1.as_deref() == Some("number");
            let mut cases = vec![(json!(item.name), Some(item.id))];
            cases.extend(item.match_name.map(|match_name| (json!(match_name), named(reads.0 == "nameOrMatchName"))));
            cases.push((json!(item.id.to_string()), named(digits_fall_to_number)));
            cases.push((json!(item.place.to_string()), named(digits_fall_to_number && place_is_read)));
            cases
        }
        // An id alone is never a place: the text of a place, and of an id no item has, names nothing.
        ("id", 0) => vec![(json!(format!("@{}", item.id)), named(reads.0 == "id")), (json!(format!("@{}", item.place)), None)],
        other => panic!("the model lists a writing this test cannot write: {other:?}"),
    }
}

#[test]
fn the_engine_reads_every_form_of_reference_for_every_kind_of_item_as_the_model_says() {
    let model = model();
    let forms = model["referenceForms"].as_array().unwrap();
    assert_eq!(forms.iter().map(|form| form["form"].as_str().unwrap()).collect::<Vec<_>>(), ["number", "place", "name", "id"]);
    let kinds: Vec<&str> = forms[0]["readings"].as_array().unwrap().iter().map(|each| each["item"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["composition", "layer", "tracker", "effect", "mask"]);
    for kind in ["composition", "layer", "tracker", "effect", "mask"] {
        let mut scene = scene(kind);
        let number = reading(&model, "number", kind);
        for form in forms {
            let word = form["form"].as_str().unwrap();
            let reads = reading(&model, word, kind);
            for (writing, shape) in form["writings"].as_array().unwrap().iter().map(|each| each["shape"].as_str().unwrap()).enumerate() {
                for k in 0..scene.items.len() {
                    for (reference, expected) in written(word, writing, &scene.items[k], &reads, &number) {
                        assert!(shape == "number" && reference.is_number() || shape == "string" && reference.is_string(), "{word} {writing}: {reference}");
                        assert_eq!(scene.resolve(&reference), expected, "a {kind} written as {word}, writing {writing}: {reference}");
                    }
                }
            }
        }
    }
}
