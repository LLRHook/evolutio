//! Package just the simulation, its view and the two-dish game for offline play.
//! The regular application and the player's files are not inputs.

use base64::{Engine, engine::general_purpose::STANDARD};
use std::fs;
use std::path::Path;

const MODULES: &[&str] = &[
    "vita.js",
    "camera.js",
    "colors.js",
    "body-geometry.js",
    "effects.js",
    "renderer.js",
    "shaders/gl-helpers.js",
    "shaders/body-pass.js",
    "shaders/light-pass.js",
    "shaders/fx-pass.js",
];

fn text(root: &Path, name: &str) -> Result<String, String> {
    fs::read_to_string(root.join(name))
        .map(|s| s.replace("\r\n", "\n"))
        .map_err(|e| format!("Could not read {name}: {e}"))
}

fn encoded(root: &Path, name: &str) -> Result<String, String> {
    fs::read(root.join(name))
        .map(|bytes| STANDARD.encode(bytes))
        .map_err(|e| format!("Could not read {name}: {e}"))
}

fn script(name: &str, source: &str) -> String {
    // Inline modules have no directory of their own. The import map gives
    // the existing renderer's local imports the same names as the game uses.
    let code = if name == "renderer.js" {
        source.replace(" from \"./", " from \"game/")
    } else {
        source.to_owned()
    };
    let url = STANDARD.encode(code);
    format!(r#""game/{name}":"data:text/javascript;base64,{url}""#)
}

fn notices(root: &Path) -> Result<String, String> {
    [
        "LICENSE",
        "docs/look/FONT-LICENSE.txt",
        "THIRD-PARTY-LICENSES",
    ]
    .iter()
    .map(|file| text(root, file))
    .collect::<Result<Vec<_>, _>>()
    .map(|s| s.join("\n\n").replace('&', "&amp;").replace('<', "&lt;"))
}

pub(super) fn build(root: &Path) -> Result<(), String> {
    let folder = root.join("docs/skies");
    let game = root.join("genome/game");
    let mut modules = Vec::new();
    for name in MODULES {
        modules.push(script(name, &text(&game, name)?));
    }
    for name in ["pair.js", "view.js"] {
        modules.push(script(name, &text(&folder, name)?));
    }
    let document = text(&folder, "index.html")?
        .replace("/* theme */", &text(&folder, "theme.css")?)
        .replace("__FONT__", &encoded(&game, "FamiljenGrotesk.woff2")?)
        .replace("__MODULES__", &modules.join(","))
        .replace("__ENGINE__", &encoded(root, "genome/engine/vita.wasm")?)
        .replace("__LAWS__", &STANDARD.encode(text(&game, "laws.json")?))
        .replace("/* play */", &text(&folder, "play.js")?)
        .replace("<!-- notices -->", &notices(root)?);
    let dir = root.join("dist");
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create the output folder: {e}"))?;
    fs::write(dir.join("two-skies.html"), document)
        .map_err(|e| format!("Could not write Two skies: {e}"))?;
    println!("Open dist/two-skies.html in a browser. No server needed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_imports_resolve_without_a_server() {
        let src = text(&crate::repo_root().unwrap(), "genome/game/renderer.js").unwrap();
        let data = script("renderer.js", &src);
        let url = data.split_once("base64,").unwrap().1.trim_end_matches('"');
        let module = String::from_utf8(STANDARD.decode(url).unwrap()).unwrap();
        let mut count = 0;
        for line in module.lines().filter(|line| line.starts_with("import ")) {
            let (_, file) = line.split_once(" from \"game/").expect("local module");
            let name = file.trim_end_matches("\";");
            assert!(MODULES.contains(&name), "missing {name}");
            count += 1;
        }
        assert!(count > 0);
    }
}
