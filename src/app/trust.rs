//! Manage remembered endpoint trust without changing active workers' identity policy.
use super::*;

impl App {
    pub(super) fn show_trust(&mut self, endpoint: Option<String>) {
        self.remote.release();
        self.trust_endpoint =
            endpoint.or_else(|| self.settings.certificates.keys().next().cloned());
        self.trust_open = true;
    }

    pub(super) fn endpoint_in_use(&self, endpoint: &str) -> bool {
        std::iter::once(&self.remote)
            .chain(self.background.iter())
            .any(|desktop| {
                desktop.session.is_some()
                    && desktop
                        .active_profile
                        .as_ref()
                        .and_then(|profile| profile.validate().ok())
                        .is_some_and(|target| target.key() == endpoint)
            })
    }

    pub(super) fn forget_trust(&mut self, endpoint: &str) -> Result<()> {
        anyhow::ensure!(
            !self.endpoint_in_use(endpoint),
            "Close connections to this server before forgetting trust."
        );
        let previous = self.settings.certificates.remove(endpoint);
        if let Err(error) = self.persist() {
            if let Some(previous) = previous {
                self.settings
                    .certificates
                    .insert(endpoint.to_owned(), previous);
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn trust_dialog(&mut self, ctx: &egui::Context) {
        if !self.trust_open {
            return;
        }
        egui::Modal::new(egui::Id::new("server_trust")).show(ctx, |ui| {
            ui.set_width(480.0);
            let mut endpoints: Vec<_> = self.settings.certificates.keys().cloned().collect();
            if let Some(endpoint) = &self.trust_endpoint && !endpoints.contains(endpoint) { endpoints.push(endpoint.clone()); }
            egui::ComboBox::from_id_salt("trust_endpoint")
                .selected_text(self.trust_endpoint.as_deref().unwrap_or("No remembered servers"))
                .show_ui(ui, |ui| {
                    for endpoint in endpoints { ui.selectable_value(&mut self.trust_endpoint,Some(endpoint.clone()),endpoint); }
                });
            if let Some(endpoint) = self.trust_endpoint.clone() {
                if let Some(fingerprint) = self.settings.certificates.get(&endpoint).cloned() {
                    ui.label("Remembered SHA-256 fingerprint");
                    ui.add(egui::Label::new(RichText::new(&fingerprint).monospace()).wrap().selectable(true));
                    if ui.button("Copy fingerprint").clicked() { ctx.copy_text(fingerprint); }
                    let in_use = self.endpoint_in_use(&endpoint);
                    if in_use { ui.label("Close connections to this server before forgetting trust."); }
                    if ui.add_enabled(!in_use && self.storage_error.is_none(),egui::Button::new("Forget remembered certificate")).clicked() {
                        match self.forget_trust(&endpoint) {
                            Ok(()) => self.notice=Some("Remembered certificate removed. Future connections still verify server identity.".into()),
                            Err(error) => self.notice=Some(format!("Could not forget certificate: {error:#}")),
                        }
                    }
                } else {
                    ui.label("No remembered certificate exception.");
                }
                ui.label(RichText::new("New connections use system certificate checks. Unverified certificates require approval.").small().color(MUTED));
            }
            if ui.button("Close").clicked() { self.trust_open=false; }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forgetting_trust_is_scoped_persistent_and_rolls_back_failed_writes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let mut app = App::load(&egui::Context::default(), Ok(Store { path: path.clone() }));
        app.settings
            .certificates
            .insert("lab.example:3389".into(), "AA".into());
        app.settings
            .certificates
            .insert("other.example:3389".into(), "BB".into());
        app.persist().unwrap();
        app.forget_trust("lab.example:3389").unwrap();
        assert!(!app.settings.certificates.contains_key("lab.example:3389"));
        assert_eq!(
            Store { path: path.clone() }
                .load()
                .unwrap()
                .certificates
                .get("other.example:3389")
                .unwrap(),
            "BB"
        );
        // Saving over a directory fails; the in-memory pin must remain enforced.
        app.store.as_mut().unwrap().path = directory.path().to_owned();
        assert!(app.forget_trust("other.example:3389").is_err());
        assert_eq!(
            app.settings.certificates.get("other.example:3389").unwrap(),
            "BB"
        );
    }
}
