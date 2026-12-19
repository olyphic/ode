//! Explicit static-location actions; merely rendering a location never contacts a map service.
use super::*;
use crate::backend::location::{LocationAttachment, LocationStatus};

#[derive(Clone, Copy)]
enum LocationAction {
    CopyCoordinates,
    CopyGeoUri,
    OpenMap,
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use opentui::testing::TestApp;

    use super::*;

    fn message(uri: &str) -> MessageItem {
        MessageItem {
            id: Some("$location".into()),
            location: Some(LocationAttachment {
                description: "Synthetic meeting place".into(),
                status: crate::backend::location::parse_geo_uri(uri),
            }),
            ..Default::default()
        }
    }

    fn setup(message: &MessageItem, inspector: bool) -> (TestApp, ClientUi, View) {
        let app = TestApp::with_options(120, 40, appearance::options());
        let ui = ClientUi::build(&app, "@you:example.org", None, true);
        // Isolate this surface from the built client's borders and independently
        // positioned chrome; z-index does not make terminal text opaque.
        app.root().clear();
        {
            let mut model = ui.model.borrow_mut();
            let view = ViewKey { room: "!location:example.org".into(), thread: None };
            model.view = Some(view.clone());
            model.snapshot.view = Some(view);
            model.snapshot.messages = vec![message.clone()];
        }
        let card = View::new(&app)
            .absolute()
            .position(Edge::Left, 0)
            .position(Edge::Top, 0)
            .width(110)
            .height(12)
            .z_index(100)
            .bg(app.theme().background);
        app.root().add(&card);
        if inspector {
            ui.render_location_details(&app, &card, message);
        } else {
            ui.render_location(&app, &card, message);
        }
        app.render();
        (app, ui, card)
    }

    fn click_label(app: &TestApp, label: &str) {
        let frame = app.render();
        for y in 0..frame.height {
            for x in 0..frame.width {
                let mut candidate = String::new();
                for column in x..frame.width {
                    candidate.push_str(&frame.cell(column, y).unwrap().symbol);
                    if candidate == label {
                        app.click(x as u16, y as u16);
                        return;
                    }
                    if !label.starts_with(&candidate) {
                        break;
                    }
                }
            }
        }
        panic!("Missing synthetic control {label:?}: {}", frame.text());
    }

    #[test]
    fn copy_controls_on_both_surfaces_use_the_actual_attached_widget() {
        for inspector in [false, true] {
            let (app, ui, _card) = setup(&message("geo:12.5,8.5"), inspector);
            click_label(&app, "Copy coordinates");
            assert!(matches!(
                ui.status.text().as_str(),
                "Location copied." | "Clipboard is unavailable in this terminal."
            ));
        }
    }

    #[test]
    fn stale_controls_reject_changed_location_before_copying() {
        let (app, ui, _card) = setup(&message("geo:12.5,8.5"), false);
        ui.model.borrow_mut().snapshot.messages[0] = message("geo:13,9");
        click_label(&app, "Copy geo URI");
        assert_eq!(ui.status.text(), "That location changed. Open its actions again.");
    }

    #[test]
    fn invalid_and_unsupported_locations_have_no_coordinate_controls() {
        for uri in ["geo:91,0", "geo:1,2;crs=other"] {
            let (app, _ui, _card) = setup(&message(uri), false);
            let frame = app.render().text();
            assert!(!frame.contains("Copy coordinates"));
            assert!(!frame.contains("Copy geo URI"));
            assert!(!frame.contains("Open in OpenStreetMap"));
        }
    }

    #[test]
    fn unrevealed_spoiler_conceals_description_coordinates_and_actions() {
        use crate::backend::rich_text::{RichBody, RichRun};

        let mut message = message("geo:12.5,8.5");
        message.rich_body = Some(Arc::new(RichBody {
            runs: vec![RichRun {
                text: "Secret".into(),
                spoiler: true,
                ..Default::default()
            }],
            ..Default::default()
        }));
        let (app, _ui, _card) = setup(&message, false);
        let frame = app.render().text();
        assert!(frame.contains("Location concealed"));
        for secret in [
            "Synthetic meeting place",
            "12.5",
            "Copy coordinates",
            "Open in OpenStreetMap",
        ] {
            assert!(!frame.contains(secret));
        }
    }
}

#[derive(Clone)]
struct LocationOrigin {
    target: message_interaction::Target,
    expected: LocationAttachment,
    dialog: Option<Dialog>,
    dialog_epoch: u64,
}

fn exposed(message: &MessageItem, revealed: bool) -> bool {
    message
        .rich_body
        .as_ref()
        .is_none_or(|rich| !rich.has_spoilers() || revealed)
}

impl ClientUi {
    pub(super) fn render_location(&self, app: &App, card: &View, message: &MessageItem) {
        self.render_location_surface(app, card, message, false);
    }

    pub(super) fn render_location_details(&self, app: &App, body: &View, message: &MessageItem) {
        self.render_location_surface(app, body, message, true);
    }

    fn render_location_surface(
        &self,
        app: &App,
        container: &View,
        message: &MessageItem,
        inspector: bool,
    ) {
        let Some(attachment) = &message.location else {
            return;
        };
        container.add(&Text::new(app, "Location").bold().shrink(0.0));
        if !exposed(message, self.spoilers_revealed(message)) {
            container.add(
                &Text::new(app, "[Location concealed]")
                    .fg(app.theme().muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
            return;
        }
        if !attachment.description.is_empty() {
            container.add(
                &Text::new(app, &attachment.description)
                    .selectable(true)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
        }
        let LocationStatus::Valid(location) = &attachment.status else {
            container.add(
                &Text::new(
                    app,
                    attachment
                        .status
                        .unavailable_reason()
                        .unwrap_or("This location is unavailable."),
                )
                .fg(app.theme().muted)
                .wrap(WrapMode::Word)
                .shrink(0.0),
            );
            return;
        };
        container.add(
            &Text::new(app, format!("{}, {}", location.latitude(), location.longitude()))
                .selectable(true)
                .wrap(WrapMode::Word)
                .shrink(0.0),
        );
        if let Some(altitude) = location.altitude() {
            container.add(
                &Text::new(app, format!("Altitude: {altitude} m"))
                    .fg(app.theme().muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
        }
        if let Some(uncertainty) = location.uncertainty() {
            container.add(
                &Text::new(app, format!("Uncertainty: {uncertainty} m"))
                    .fg(app.theme().muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
        }
        let origin = {
            let model = self.model.borrow();
            let Some(target) = model
                .view
                .as_ref()
                .and_then(|view| message_interaction::Target::new(view, message))
            else {
                return;
            };
            // Location composition is not part of S7. As with media actions, only
            // accepted remote identity grants these controls.
            if target.transaction_id.is_some() || message.pending {
                return;
            }
            LocationOrigin {
                target,
                expected: attachment.clone(),
                dialog: model.dialog,
                dialog_epoch: model.dialog_epoch,
            }
        };
        let controls = View::new(app).row().flex_wrap(Wrap::Wrap).gap(1).shrink(0.0);
        for (label, operation) in [
            ("Copy coordinates", LocationAction::CopyCoordinates),
            ("Copy geo URI", LocationAction::CopyGeoUri),
            ("Open in OpenStreetMap", LocationAction::OpenMap),
        ] {
            let origin_control = Rc::new(RefCell::new(None::<WeakWidget>));
            let weak = origin_control.clone();
            let ui = self.clone();
            let origin = origin.clone();
            let action =
                move |cx: &mut Cx<'_>| {
                    if !weak.borrow().as_ref().and_then(WeakWidget::upgrade).is_some_and(
                        |control| control.is_shown() && dialog::is_attached(cx, &control),
                    ) {
                        return;
                    }
                    let valid_epoch = {
                        let model = ui.model.borrow();
                        model.dialog == origin.dialog && model.dialog_epoch == origin.dialog_epoch
                    };
                    if !valid_epoch {
                        return;
                    }
                    let current =
                        ui.resolve_message_target(&origin.target).map(|(_, message)| message);
                    let Some(current) = current.filter(|message| {
                        !message.pending &&
                            message.location.as_ref() == Some(&origin.expected) &&
                            exposed(message, ui.spoilers_revealed(message))
                    }) else {
                        ui.set_status("That location changed. Open its actions again.");
                        return;
                    };
                    let Some(location) = current
                        .location
                        .as_ref()
                        .and_then(|attachment| attachment.status.location())
                    else {
                        return;
                    };
                    match operation {
                        LocationAction::CopyCoordinates | LocationAction::CopyGeoUri => {
                            let copied = cx.copy_to_clipboard(&match operation {
                                LocationAction::CopyCoordinates => location.coordinates(),
                                LocationAction::CopyGeoUri => location.geo_uri().to_owned(),
                                LocationAction::OpenMap => unreachable!(),
                            });
                            ui.set_status(if copied {
                                "Location copied."
                            } else {
                                "Clipboard is unavailable in this terminal."
                            });
                        },
                        LocationAction::OpenMap => {
                            // All model borrows were dropped before OS dispatch. Detached launch
                            // performs no map/geocoder request here and never waits for the browser.
                            ui.set_status(if open::that_detached(location.map_url()).is_ok() {
                                "Requested OpenStreetMap."
                            } else {
                                "Could not open OpenStreetMap."
                            });
                        },
                    }
                };
            let control = if inspector {
                // The canonical inspector path registers tab/focus restoration. Its
                // callback retains the same attachment and stale-control guard above.
                self.inspector_control(app, label, action)
            } else {
                let control = components::action_label(app, label, ActionRole::Secondary);
                components::activate(&control, action);
                control
            };
            *origin_control.borrow_mut() = Some(control.downgrade());
            controls.add(&control);
        }
        container.add(&controls);
    }
}
