use super::*;

impl App {
    pub(super) fn toggle_favorite(&mut self, id: Uuid) {
        let Some(profile) = self
            .settings
            .connections
            .iter_mut()
            .find(|profile| profile.id == id)
        else {
            return;
        };
        profile.favorite = !profile.favorite;
        let favorite = profile.favorite;
        if let Err(error) = self.persist() {
            self.settings
                .connections
                .iter_mut()
                .find(|profile| profile.id == id)
                .unwrap()
                .favorite = !favorite;
            self.notice = Some(format!("Could not save favorite: {error:#}"));
            return;
        }
        if self.draft.id == id {
            self.draft.favorite = favorite;
        }
        for desktop in std::iter::once(&mut self.remote).chain(self.background.iter_mut()) {
            if let Some(profile) = desktop
                .active_profile
                .as_mut()
                .filter(|profile| profile.id == id)
            {
                profile.favorite = favorite;
            }
        }
    }

    pub(super) fn mark_recent(&mut self, ids: &[Uuid]) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let previous: Vec<_> = self
            .settings
            .connections
            .iter()
            .map(|profile| profile.last_connected)
            .collect();
        for profile in &mut self.settings.connections {
            if ids.contains(&profile.id) {
                profile.last_connected = Some(now);
            }
        }
        if let Err(error) = self.persist() {
            for (profile, previous) in self.settings.connections.iter_mut().zip(previous) {
                profile.last_connected = previous;
            }
            self.notice = Some(format!("Could not save recent connections: {error:#}"));
            return;
        }
        if ids.contains(&self.draft.id) {
            self.draft.last_connected = Some(now);
        }
        for desktop in std::iter::once(&mut self.remote).chain(self.background.iter_mut()) {
            if let Some(profile) = desktop
                .active_profile
                .as_mut()
                .filter(|profile| ids.contains(&profile.id))
            {
                profile.last_connected = Some(now);
                desktop.reveal_active = true;
            }
        }
    }

    pub(super) fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut path) = self.export_path.clone() else {
            return;
        };
        egui::Modal::new(egui::Id::new("export_contacts")).show(ctx,|ui| {
            ui.label("Save contacts");
            ui.add(egui::TextEdit::singleline(&mut path).desired_width(420.0));
            self.export_path=Some(path.clone());
            ui.label(RichText::new("Includes server addresses and usernames. Passwords and certificate trust are excluded.").small().color(MUTED));
            ui.horizontal(|ui| {
                if ui.add_enabled(self.export_result.is_none(),egui::Button::new("Export").fill(ACCENT)).clicked() {
                    let profiles=self.settings.connections.clone();
                    let (tx,rx)=std::sync::mpsc::sync_channel(1);
                    match std::thread::Builder::new().name("rdper-export".into()).spawn(move|| {
                        let result=crate::contacts::export(std::path::Path::new(&path),&profiles).map_err(|error|format!("{error:#}"));
                        let _=tx.send(result);
                    }) {
                        Ok(_)=>self.export_result=Some(rx),
                        Err(_)=>self.notice=Some("Could not start contact export.".into()),
                    }
                }
                if ui.button("Close").clicked() { self.export_path=None; }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn favorites_and_successful_connection_history_persist_without_vault_requests() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let ctx = egui::Context::default();
        let mut app = App::load(&ctx, Ok(Store { path: path.clone() }));
        app.draft = Profile {
            address: "lab.example".into(),
            username: "alice".into(),
            ..Profile::default()
        };
        let id = app.draft.id;
        app.settings.connections.push(app.draft.clone());
        app.toggle_favorite(id);
        app.mark_recent(&[id]);
        let loaded = Store { path }.load().unwrap();
        assert!(loaded.connections[0].favorite);
        assert!(loaded.connections[0].last_connected.is_some());
        assert!(app.credentials.replies.try_recv().is_err());
        assert!(loaded.connections[0].duplicate().last_connected.is_none());
    }
}
