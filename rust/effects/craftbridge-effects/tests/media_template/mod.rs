//! A template with a media control, made by the app's own commands inside a container: the one maker
//! the template tests and the tests of the method table share, so what a media control is is written
//! once.

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The template's file in the container, and the picture to put in its Photo control's place.
pub const FILE: &str = "card.ectemplate";
pub const REPLACEMENT: &str = "sam.png";

/// A template made with the plugin's own commands in `container`, through `app`: a `size` composition of
/// `seconds` seconds at 30 frames a second, a Name text control named in `font`, a `media` control over a
/// small picture of the colour `picture`, a Colour control on the background's Fill and an Opacity control
/// on the name. Answers the template's path and a green picture to put in its place.
pub fn make_over(
    app: &mut EffectCraftApp,
    container: &Path,
    size: (u32, u32),
    seconds: f64,
    font: &str,
    picture: [u8; 3],
    media: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let (photo, replacement) = (container.join("photo.png"), container.join(REPLACEMENT));
    for (file, colour) in [(&photo, picture), (&replacement, [30, 200, 30])] {
        image::RgbImage::from_pixel(32, 32, image::Rgb(colour)).save(file).map_err(|e| format!("the picture is written: {e}"))?;
    }
    let template = container.join(FILE);
    let mut exec = |command: &str, params: Value| app.request("exec", json!({"command": command, "params": params})).map_err(|e| format!("{command}: {e}"));
    exec("comp.new", json!({"name": "Card", "width": size.0, "height": size.1, "duration": seconds, "frameRate": 30}))?;
    exec("layer.newSolid", json!({"comp": 1, "name": "Bg", "color": "#223344"}))?;
    exec("effect.apply", json!({"layers": ["Bg"], "effect": "fill"}))?;
    exec("layer.newText", json!({"comp": 1, "text": "Hello", "name": "Name", "font": font}))?;
    let imported = exec("file.import", json!({"paths": [photo.display().to_string()]}))?;
    let item = imported.pointer("/items/0").cloned().ok_or("the picture imports as an item")?;
    let added = exec("layer.addItem", json!({"comp": 1, "item": item}))?;
    let layer = added.get("layer").cloned().ok_or("the picture is added as a layer")?;
    for (time, at) in [(0, [20, 20]), (1, [70, 40])] {
        exec("prop.addKey", json!({"comp": 1, "layer": layer, "path": "transform/position", "time": time, "value": at}))?;
    }
    exec("essential.addProperty", json!({"comp": 1, "layer": "Name", "path": "text/sourceText", "name": "Name"}))?;
    exec("essential.addMedia", json!({"layer": layer, "name": media}))?;
    exec("essential.addProperty", json!({"comp": 1, "layer": "Bg", "path": "effects/#1/color", "name": "Colour"}))?;
    exec("essential.addProperty", json!({"comp": 1, "layer": "Name", "path": "transform/opacity", "name": "Opacity"}))?;
    exec("essential.exportTemplate", json!({"comp": 1, "path": template.display().to_string()}))?;
    Ok((template, replacement))
}
