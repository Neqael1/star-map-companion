//! The hull models in `web/models`, simplified from the game's own, which belong to Cloud Imperium Games.
//! `build.rs` lists them, so adding a file there is enough to have it in the app.

/// Every vehicle with a hull model: its name, game classes, shield sides and size.
/// For the route `/api/hulls`, which the status board will need.
#[allow(dead_code)]
pub const HULLS: &str = include_str!("../data/hulls.json");

/// File name and contents, sorted by name.
static MODELS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/ship_models.rs"));

/// The model that `/models/<file>` serves.
pub fn ship_model(file: &str) -> Option<&'static [u8]> {
    let found = MODELS
        .binary_search_by(|(name, _)| (*name).cmp(file))
        .ok()?;
    Some(MODELS[found].1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::BTreeSet;

    /// The files that a list of vehicles points to. Fails for a vehicle without one.
    fn files(list: &str, vehicles: &str, model: &str) -> BTreeSet<String> {
        let data: Value = serde_json::from_str(list).unwrap();
        let vehicles = data[vehicles].as_array().unwrap().iter();
        vehicles
            .map(|vehicle| {
                let path = vehicle.pointer(model).and_then(Value::as_str);
                let file = path.and_then(|path| path.strip_prefix("/models/"));
                file.unwrap_or_else(|| panic!("{} has no model", vehicle["id"]))
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn every_hull_and_cargo_ship_has_a_model_and_every_model_is_used() {
        let hulls = files(HULLS, "hulls", "/model");
        let ships = files(
            include_str!("../data/cargo-ships.json"),
            "ships",
            "/scene/model",
        );
        assert!(ships.is_subset(&hulls));
        let models: BTreeSet<_> = MODELS.iter().map(|(name, _)| (*name).to_owned()).collect();
        assert_eq!(hulls, models);
        for file in &hulls {
            assert!(ship_model(file).unwrap().starts_with(b"glTF"), "{file}");
        }
    }

    #[test]
    fn serves_nothing_but_models() {
        for file in ["", "none.glb", "../main.rs", "polaris.GLB"] {
            assert!(ship_model(file).is_none(), "{file}");
        }
    }
}
