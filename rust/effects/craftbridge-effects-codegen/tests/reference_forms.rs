//! The reference forms the facade model lists, asked of the pinned engine itself: for each kind of item, a
//! session holds items that differ in id, place and name, and every form is written as the model says it is
//! written and read back through a command of the engine that resolves a reference of that kind. What the
//! engine answers must be what the model's reading for that form and kind says, so a reading the model gets
//! wrong, or one the engine changes at a new pin, fails here by form and kind.
//!
//! A scene grows until one item's place is another item's id, so the number that is both is asked too: the
//! model says an id is read before a place, and a reading of places first would name the other item.

// The code is test code throughout, so clippy reads it as such: its helpers use the calls the crate's
// tests may use, which it reads as production code in a file of `tests/` that is not marked.
#[cfg(test)]
mod checks {
    use effectcraft_engine::{EngineError, Session};
    use serde_json::{Value, json};

    /// The most items a scene adds while it looks for a place that is also an id.
    const MOST_ITEMS: usize = 200;

    /// One item of a scene: the ways a reference can name it, and an effect's match name.
    struct Item {
        id: u64,
        place: u64,
        name: String,
        match_name: Option<&'static str>,
    }

    /// A session holding items of one kind, in the order of their places.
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

    /// The effects a scene applies first: three that differ in name and in match name. The ones after are
    /// the first again, which the engine names `Gaussian Blur 2`, `Gaussian Blur 3`, and so on.
    const EFFECTS: [(&str, &str); 3] = [("Gaussian Blur", "ec.blur.gaussian"), ("Tint", "ec.color.tint"), ("Invert", "ec.channel.invert")];

    /// Make the item number `k` of `kind` (counted from 0) and say what it is: its id, name and match name.
    /// A composition and a tracker are also named `@1`, a layer and a tracker `#2`: spellings of the id and
    /// place forms, which the name form's reading says the engine reads as those forms first.
    fn make(session: &mut Session, kind: &str, host: u64, k: usize) -> (u64, String, Option<&'static str>) {
        match kind {
            "composition" => {
                let name = ["Alpha", "Beta", "Gamma", "@1"][k];
                (id_of(&run(session, "comp.new", json!({"name": name, "width": 64, "height": 64, "duration": 4})), "comp"), name.to_string(), None)
            }
            "layer" => {
                let name = ["Alpha", "Beta", "Gamma", "#2"].get(k).map_or_else(|| format!("Filler {k}"), |name| name.to_string());
                (id_of(&run(session, "layer.newSolid", json!({"name": name})), "layer"), name, None)
            }
            "tracker" => {
                let id = id_of(&run(session, "track.new", json!({"layer": host})), "tracker");
                if let Some(name) = ["@1", "#2"].get(k.wrapping_sub(3)) {
                    run(session, "track.options", json!({"layer": host, "tracker": id, "name": name}));
                    return (id, name.to_string(), None);
                }
                (id, format!("Tracker {}", k + 1), None)
            }
            "effect" => {
                let (name, match_name) = EFFECTS.get(k).copied().unwrap_or(EFFECTS[0]);
                let id = id_of(&run(session, "effect.apply", json!({"effect": name, "layers": [host]}))["effects"], 0);
                (id, if k < EFFECTS.len() { name.to_string() } else { format!("{name} {}", k - 1) }, Some(match_name))
            }
            "mask" => {
                let id = id_of(&run(session, "mask.new", json!({"layer": host, "vertices": [[0, 0], [10, 0], [10, 10]], "closed": true})), "mask");
                (id, format!("Mask {}", k + 1), None)
            }
            other => panic!("the model lists a kind of item this test has no scene for: {other}"),
        }
    }

    /// The scene of one kind of item. A layer is added above the ones before it, so its place counts from the
    /// last one added; the others are placed in the order they were made. A composition has no place, so its
    /// items are given numbers that are no id: what a caller who took it for a layer would write.
    fn scene(kind: &'static str) -> Scene {
        let mut session = Session::default();
        // The other kinds need a composition and a layer to hold their items; a composition's scene makes its own.
        let host = if kind == "composition" {
            0
        } else {
            run(&mut session, "comp.new", json!({"name": "Alpha", "width": 64, "height": 64, "duration": 4}));
            id_of(&run(&mut session, "layer.newSolid", json!({"name": "Host"})), "layer")
        };
        // The host is the first layer of the layer scene, the lowest, so it is an item there too.
        let mut made: Vec<(u64, String, Option<&'static str>)> = if kind == "layer" { vec![(host, "Host".to_string(), None)] } else { vec![] };
        let fixed = match kind {
            "composition" | "layer" => 4,
            "tracker" => 5,
            _ => 3,
        };
        let mut k = 0;
        loop {
            made.push(make(&mut session, kind, host, k));
            k += 1;
            let items = placed(kind, &made);
            let shared = shared_number(&items);
            if k >= fixed && (kind == "composition" || shared.is_some() || k >= MOST_ITEMS) {
                if kind != "composition" {
                    assert!(shared.is_some(), "{kind}: no place came to equal another item's id in {k} items");
                }
                return Scene { session, kind, host, items };
            }
        }
    }

    /// `made` in the order of the places, each with the place it stands at.
    fn placed(kind: &str, made: &[(u64, String, Option<&'static str>)]) -> Vec<Item> {
        let mut order: Vec<_> = made.iter().collect();
        if kind == "layer" {
            order.reverse();
        }
        order
            .into_iter()
            .enumerate()
            .map(|(at, (id, name, match_name))| Item {
                id: *id,
                place: if kind == "composition" { 1000 + at as u64 } else { at as u64 + 1 },
                name: name.clone(),
                match_name: *match_name,
            })
            .collect()
    }

    /// The number that is one item's place and another's id: the pair (the id of the item standing at that place, the id the other holds).
    fn shared_number(items: &[Item]) -> Option<(u64, u64)> {
        items.iter().find_map(|stands| items.iter().find(|holds| holds.id == stands.place && holds.id != stands.id).map(|holds| (stands.id, holds.id)))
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
            match self.session.execute(command, params) {
                Ok(answer) => answer[key].as_u64(),
                Err(error) if is_a_miss(&error) => None,
                Err(error) => panic!("a {} reference {reference} was refused for another reason than that nothing answers to it: {error:?}", self.kind),
            }
        }
    }

    /// Whether `error` is the engine saying that nothing answers to a reference: a composition that is
    /// none (`NoSuchComp`), or a refusal of the command that words it as the engine's resolvers do. Any other
    /// refusal is no answer about the reference.
    fn is_a_miss(error: &EngineError) -> bool {
        match error {
            EngineError::NoSuchComp(_) => true,
            EngineError::BadParams { msg, .. } => {
                ["no layer ", "no such effect ", "no such mask or shape path ", "has no such tracker"].iter().any(|words| msg.contains(words))
            }
            _ => false,
        }
    }

    fn model() -> Value {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join("facade-model.json");
        serde_json::from_str(&std::fs::read_to_string(file).expect("the facade model is committed")).expect("the facade model is JSON")
    }

    /// What the model's reading of one kind of item says in one form: `reads` and `otherwise`, and for the
    /// name form the forms the engine reads before a name.
    #[derive(Clone)]
    struct Read {
        reads: String,
        otherwise: Option<String>,
        shadowed_by: Vec<String>,
    }

    fn reading(model: &Value, form: &str, item: &str) -> Read {
        let form = model["referenceForms"].as_array().unwrap().iter().find(|each| each["form"] == form).unwrap();
        let reading = form["readings"].as_array().unwrap().iter().find(|each| each["item"] == item).unwrap_or_else(|| panic!("no reading of a {item}"));
        Read {
            reads: reading["reads"].as_str().unwrap().to_string(),
            otherwise: reading["otherwise"].as_str().map(str::to_string),
            shadowed_by: reading["shadowedBy"].as_array().into_iter().flatten().map(|word| word.as_str().unwrap().to_string()).collect(),
        }
    }

    /// The readings of one kind: the form being tried, and the number form's, which a number, and a name of
    /// digits, falls to.
    struct Readings {
        form: Read,
        number: Read,
    }

    impl Readings {
        /// The item a number names by the number form's reading: the one with that id before any at that place.
        fn number(&self, items: &[Item], number: u64) -> Option<u64> {
            let by_id = items.iter().find(|item| item.id == number).map(|item| item.id);
            let by_place = || usize::try_from(number).ok().and_then(|place| place.checked_sub(1)).and_then(|at| items.get(at)).map(|item| item.id);
            by_id.or_else(|| if self.number.otherwise.as_deref() == Some("place") { by_place() } else { None })
        }

        /// The first item, in the order of the places, that a text names by name, or by match name where the
        /// form reads that too.
        fn named(&self, items: &[Item], text: &str) -> Option<u64> {
            let match_too = self.form.reads == "nameOrMatchName";
            let digits = |lead: char| {
                text.strip_prefix(lead).and_then(|rest| if rest.chars().all(|each| each.is_ascii_digit()) { rest.parse::<u64>().ok() } else { None })
            };
            // The engine reads the forms the model lists before it looks for a name.
            if let Some(place) = digits('#').filter(|_| self.form.shadowed_by.iter().any(|word| word == "place")) {
                return usize::try_from(place).ok().and_then(|place| place.checked_sub(1)).and_then(|at| items.get(at)).map(|item| item.id);
            }
            if let Some(id) = digits('@').filter(|_| self.form.shadowed_by.iter().any(|word| word == "id")) {
                return items.iter().find(|item| item.id == id).map(|item| item.id);
            }
            items.iter().find(|item| item.name == text || (match_too && item.match_name == Some(text))).map(|item| item.id)
        }
    }

    /// The references one writing of one form gives for `item`, each with the id the model's readings say the
    /// engine takes it to name.
    fn written(form: &str, writing: usize, item: &Item, items: &[Item], reads: &Readings) -> Vec<(Value, Option<u64>)> {
        let digits = reads.form.otherwise.as_deref() == Some("number");
        match (form, writing) {
            ("number", 0) => {
                assert_eq!(reads.form.reads, "id");
                vec![(json!(item.id), reads.number(items, item.id)), (json!(item.place), reads.number(items, item.place))]
            }
            ("place", 0) => {
                let text = format!("#{}", item.place);
                let place = (reads.form.reads == "place").then(|| items.get(item.place as usize - 1).map(|item| item.id)).flatten();
                let named = if reads.form.reads == "place" { place } else { reads.named(items, &text) };
                vec![(json!(text), named)]
            }
            ("place", 1) => vec![(json!(item.place), reads.number(items, item.place))],
            ("name", 0) => {
                let digit_text = |number: u64| reads.named(items, &number.to_string()).or_else(|| if digits { reads.number(items, number) } else { None });
                // Only a reading as a name names the item by its name: a model that reads this form otherwise
                // says the text names nothing, and the engine must agree.
                let names = matches!(reads.form.reads.as_str(), "name" | "nameOrMatchName");
                let by_name = |text: &str| if names { reads.named(items, text) } else { None };
                let mut cases = vec![(json!(item.name), by_name(&item.name))];
                cases.extend(item.match_name.map(|match_name| (json!(match_name), by_name(match_name))));
                cases.push((json!(item.id.to_string()), digit_text(item.id)));
                cases.push((json!(item.place.to_string()), digit_text(item.place)));
                cases
            }
            // An id alone is never a place: where it names an item it is that item's id, and where the kind has
            // no such form the text is a name.
            ("id", 0) => {
                let id_form = |number: u64| {
                    let text = format!("@{number}");
                    let by_id = items.iter().find(|item| item.id == number).map(|item| item.id);
                    (json!(text.clone()), if reads.form.reads == "id" { by_id } else { reads.named(items, &text) })
                };
                vec![id_form(item.id), id_form(item.place), id_form(1)]
            }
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
            for form in forms {
                let word = form["form"].as_str().unwrap();
                let reads = Readings { form: reading(&model, word, kind), number: reading(&model, "number", kind) };
                for (writing, shape) in form["writings"].as_array().unwrap().iter().map(|each| each["shape"].as_str().unwrap()).enumerate() {
                    for k in 0..scene.items.len() {
                        for (reference, expected) in written(word, writing, &scene.items[k], &scene.items, &reads) {
                            assert!(shape == "number" && reference.is_number() || shape == "string" && reference.is_string(), "{word} {writing}: {reference}");
                            assert_eq!(scene.resolve(&reference), expected, "a {kind} written as {word}, writing {writing}: {reference}");
                        }
                    }
                }
            }
        }
    }

    /// The two points of the review that the table above could not show by itself, written out so a reading
    /// that fails them is named: an id is read before a place, and a name that begins with `@` is read as a name
    /// by the kinds that have no id form.
    #[test]
    fn a_number_that_is_an_id_and_a_place_names_the_id_and_an_at_name_is_a_name_for_compositions_and_trackers() {
        let model = model();
        for kind in ["layer", "tracker", "effect", "mask"] {
            let mut scene = scene(kind);
            let (stands, holds) = shared_number(&scene.items).expect("the scene holds one");
            assert_eq!(scene.resolve(&json!(holds)), Some(holds), "{kind}: the number {holds} is the id of one item and the place of {stands}");
        }
        for kind in ["composition", "tracker"] {
            let mut scene = scene(kind);
            let named = scene.items.iter().find(|item| item.name == "@1").map(|item| item.id).expect("an item named @1");
            assert_eq!(reading(&model, "id", kind).reads, "name", "{kind} has no id form");
            assert_eq!(scene.resolve(&json!("@1")), Some(named), "{kind}: `@1` names the item of that name");
        }
    }
}
