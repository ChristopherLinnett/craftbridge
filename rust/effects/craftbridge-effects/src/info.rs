//! The `info` method: the engine's state as one document, in the command line's shape (plan §14).

use craftbridge_core::Result;
use craftbridge_media::{Availability, DecodingStats, EncodingStats};
use effectcraft_automation::Backend;
use serde_json::Value;

use crate::generated::version::ENGINE_PIN;
use crate::methods::{empty_params, object, object_params, reject_unknown, tool_json};
use crate::session::with_project_identity;
use crate::shape::names;

/// The engine this plugin answers for, named as plan §21 spells it.
const ENGINE: &str = "effectcraft";

/// `info`: `{engine, version, pin, commands, effects, project, activeComp, gpu, hardwareDecoding, decoding, encoding, projectEpoch}`.
///
/// The project and active comp come from EffectCraft's own tools, so the document is the command
/// line's `info` with the plugin's identity beside it. `projectEpoch` answers the project's identity
/// ([`crate::session::with_project_identity`]), as every other read of the document's state does. `gpu` says where the engine renders
/// (plan §17): the attached device as `"<adapter> (<backend>)"`, the same words the core names the
/// device by, or — with no device attached — the session's own note of why it renders on the CPU,
/// which for a GPU that is still starting is the core's [`craftbridge_core::GPU_STARTING`],
/// or null only for a session this app did not build. `hardwareDecoding` reports whether this build has
/// a hardware decoder to use: true once an engine start's registration found one (plan §18),
/// VideoToolbox's on an iPhone, or on Android one the codec list the app handed over names; false where it
/// found none, as in the iOS Simulator, on the desktop, and on an Android device whose list names none or
/// that was handed no list. It does not say that a movie was decoded on it: EffectCraft opens the MP4, MOV
/// and Matroska movies its own reader takes with software decoders and asks for no other; only a movie that reader
/// leaves to FilmCraft's asks for a hardware one. `decoding` counts what the hardware decoders have done since the
/// process started (see [`decoding`]), so an app can tell whether one decoded anything, and that one failed and the
/// stream went on in software, and `encoding` counts which encoder made the pictures of the hardware exports (see
/// [`encoding`]).
pub(crate) fn info(backend: &mut Backend, params: &Value) -> Result<Value> {
    reject_unknown(&*object_params(params, "info")?, "info", &names(&crate::methods::NONE))?;
    let project = tool_json(backend, "get_project", &empty_params())?;
    // The command line's info keeps an absent active comp as null: a session with no comp open is a
    // state, not a failure, and the app reads it off the same key.
    let active_comp = tool_json(backend, "get_comp", &empty_params()).unwrap_or(Value::Null);
    let gpu = match backend.session() {
        Some(session) => match (&session.accel, &session.accel_note) {
            (Some(accel), _) => Value::from(accel.name()),
            (None, Some(note)) => Value::from(note.clone()),
            (None, None) => Value::Null,
        },
        None => Value::Null,
    };
    Ok(with_project_identity(
        backend,
        object([
            ("engine", Value::from(ENGINE)),
            // The engine's own constant, read where it is linked: a copy written by a regeneration would name
            // the previous engine from a change of the pin until the next regeneration.
            ("version", Value::from(effectcraft_engine::project::APP_VERSION)),
            ("pin", Value::from(ENGINE_PIN)),
            ("commands", Value::from(effectcraft_engine::command_specs().len())),
            ("effects", Value::from(effectcraft_engine::effects::registry().len())),
            ("project", project),
            ("activeComp", active_comp),
            ("gpu", gpu),
            ("hardwareDecoding", Value::Bool(decodes_on_hardware(craftbridge_media::availability()))),
            ("decoding", decoding(craftbridge_media::decoding_stats())),
            ("encoding", encoding(craftbridge_media::encoding_stats())),
        ]),
    ))
}

/// `info.decoding`: `{sessions, pictures, declined, fallbacks}`, FilmCraft's counters for its hardware
/// decoders, which only grow, so two readings measure what happened between them.
fn decoding(stats: DecodingStats) -> Value {
    object([
        ("sessions", Value::from(stats.sessions)),
        ("pictures", Value::from(stats.pictures)),
        ("declined", Value::from(stats.declined)),
        ("fallbacks", Value::from(stats.fallbacks)),
    ])
}

/// `info.encoding`: `{hardwarePictures, softwarePictures, fallbacks, lastFallbackFrame}`, the counters for the
/// movies exported through the hardware path, which only grow: a movie whose hardware encoder was lost and went
/// on in software adds one to `fallbacks`, and `lastFallbackFrame` is the first frame the software encoder made
/// in the latest such movie (null when none has), so every frame before it is the hardware's.
fn encoding(stats: EncodingStats) -> Value {
    object([
        ("hardwarePictures", Value::from(stats.hardware_pictures)),
        ("softwarePictures", Value::from(stats.software_pictures)),
        ("fallbacks", Value::from(stats.fallbacks)),
        ("lastFallbackFrame", stats.last_fallback_frame.map_or(Value::Null, Value::from)),
    ])
}

/// Whether `registered`, what the engine start's registration reported, left a hardware decoder in use: not
/// when no registration ran, nor when the device lists none or the app turned hardware decoding off.
fn decodes_on_hardware(registered: Option<Availability>) -> bool {
    matches!(registered, Some(Availability::Hardware(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_decoding_is_reported_only_for_a_registration_that_found_a_hardware_decoder() {
        assert!(decodes_on_hardware(Some(Availability::Hardware("MediaCodec"))));
        assert!(!decodes_on_hardware(Some(Availability::Unavailable)), "a device that lists no hardware decoder");
        assert!(!decodes_on_hardware(Some(Availability::Off)), "hardware decoding turned off");
        assert!(!decodes_on_hardware(None), "no registration has run");
    }

    #[test]
    fn decoding_names_each_counter_for_what_it_counts() {
        let stats = DecodingStats { sessions: 1, pictures: 5, declined: 2, fallbacks: 3 };
        assert_eq!(decoding(stats), serde_json::json!({"sessions": 1, "pictures": 5, "declined": 2, "fallbacks": 3}));
    }

    #[test]
    fn encoding_names_each_counter_for_what_it_counts() {
        let stats = EncodingStats { hardware_pictures: 3, software_pictures: 5, fallbacks: 1, last_fallback_frame: Some(3) };
        assert_eq!(encoding(stats), serde_json::json!({"hardwarePictures": 3, "softwarePictures": 5, "fallbacks": 1, "lastFallbackFrame": 3}));
        assert_eq!(encoding(EncodingStats::default()).get("lastFallbackFrame"), Some(&Value::Null));
    }
}
