use tauri::{
    Manager, Runtime,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

pub struct AndroidFileImport<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> AndroidFileImport<R> {
    pub fn import_file(&self, uri: &str) -> Result<String, String> {
        let path: String = self
            .0
            .run_mobile_plugin("importFile", serde_json::json!({ "uri": uri }))
            .map_err(|error| format!("Android document import failed: {error}"))?;
        if path.is_empty() {
            return Err("Android document import returned an empty path".to_string());
        }
        Ok(path)
    }
}

pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("paperbat-file-import")
        .setup(|app, api| {
            let handle =
                api.register_android_plugin("dev.paperbat.pdf", "PaperbatFileImportPlugin")?;
            app.manage(AndroidFileImport(handle));
            Ok(())
        })
        .build()
}
