use profiles::Registry;
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;

/// A directory with the presets of a vendor, made up by a test.
pub struct Bundle(PathBuf);
impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Bundle {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "slicer-bundle-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("Demo")).unwrap();
        Self(path)
    }
    pub fn load(&self, docs: Vec<(&str, Value)>) -> Registry {
        self.load_vendor("Example", docs)
    }
    pub fn load_vendor(&self, vendor: &str, docs: Vec<(&str, Value)>) -> Registry {
        let mut manifest = json!({"name":vendor,"version":"2.3","machine_model_list":[],"machine_list":[],"process_list":[],"filament_list":[]});
        for (i, (kind, doc)) in docs.into_iter().enumerate() {
            let file = format!("{i}.json");
            fs::write(self.0.join("Demo").join(&file), doc.to_string()).unwrap();
            manifest[format!("{kind}_list")]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":doc["name"],"sub_path":file}));
        }
        fs::write(self.0.join("Demo.json"), manifest.to_string()).unwrap();
        let mut registry = Registry::default();
        registry.load_path(&self.0).unwrap();
        registry
    }
}
