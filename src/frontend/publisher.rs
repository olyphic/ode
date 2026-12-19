//! Direct OpenTUI adapter for the backend's bounded publication contract.
use opentui::app::{AppProxy, ProxyError};

use crate::backend::model::BackendEvent;
use crate::backend::publish::{EventSink, PublishError, Publisher};

struct OpenTuiSink(AppProxy);

fn publish_error(error: ProxyError) -> PublishError {
    match error {
        ProxyError::Full => PublishError::Full,
        ProxyError::Closed => PublishError::Closed,
    }
}

impl EventSink for OpenTuiSink {
    fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
        self.0.send(event).map_err(publish_error)
    }

    fn terminal(
        &self,
        intent: crate::terminal_notifications::TerminalNotification,
    ) -> Result<(), PublishError> {
        self.0
            .post(move |cx| {
                let outcome =
                    intent.write(|bytes| cx.session().write(bytes).map_err(std::io::Error::other));
                tracing::debug!(?outcome, "Terminal notification delivery completed");
            })
            .map_err(publish_error)
    }

    fn bell(&self) -> Result<(), PublishError> {
        self.0
            .post(|cx| {
                let _ = cx.session().write(b"\x07");
            })
            .map_err(publish_error)
    }
}

impl From<AppProxy> for Publisher {
    fn from(proxy: AppProxy) -> Self {
        Self::new(OpenTuiSink(proxy))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use opentui::app::PROXY_CAPACITY;
    use opentui::testing::TestApp;

    use super::*;
    use crate::config::Notifications;
    use crate::desktop_notifications::{AccountIdentity, Producer};
    use crate::terminal_notifications::TerminalNotification;

    fn owner() -> Producer {
        crate::desktop_notifications::service().producer(AccountIdentity {
            registry: "/synthetic/frontend-terminal".into(),
            account_id: format!("{:?}", std::thread::current().id()),
        })
    }

    fn intent(owner: &Producer) -> TerminalNotification {
        let mut settings = Notifications { enabled: true, ..Default::default() };
        settings.channels.terminal = true;
        TerminalNotification::new(
            "Title",
            Some("private body"),
            settings,
            owner.publication_permit(),
        )
    }

    // Collect after preceding proxy tasks but before TestApp's headless frame
    // helper acknowledges output. Uses the same native Session output tickets
    // as an actual terminal transport, rather than inspecting an encoder result.
    fn collect(app: &TestApp) -> Arc<Mutex<Vec<u8>>> {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let captured = bytes.clone();
        app.proxy()
            .post(move |cx| {
                cx.session()
                    .drain_output(64 * 1024, |chunk| {
                        captured.lock().unwrap().extend_from_slice(chunk);
                        Ok(chunk.len())
                    })
                    .unwrap();
            })
            .unwrap();
        app.render();
        bytes
    }

    #[test]
    fn renderer_adapter_writes_one_complete_frame_and_keeps_rendering_usable() {
        let app = TestApp::new(40, 8);
        app.render();
        let owner = owner();
        let publisher = Publisher::from(app.proxy());
        publisher.terminal(intent(&owner)).unwrap();
        let bytes = collect(&app);
        assert_eq!(*bytes.lock().unwrap(), b"\x1b]777;notify;Title;private body\x1b\\");
        assert!(collect(&app).lock().unwrap().is_empty(), "no replay after rendering");
        app.render();
    }

    #[test]
    fn retirement_after_enqueue_cancels_real_proxy_output() {
        let app = TestApp::new(40, 8);
        app.render();
        let owner = owner();
        Publisher::from(app.proxy()).terminal(intent(&owner)).unwrap();
        owner.retire();
        assert!(collect(&app).lock().unwrap().is_empty());
    }

    #[test]
    fn privacy_switch_after_enqueue_removes_body_from_real_proxy_output() {
        let app = TestApp::new(40, 8);
        app.render();
        let owner = owner();
        Publisher::from(app.proxy()).terminal(intent(&owner)).unwrap();
        let profile = serde_json::from_value(serde_json::json!({"notifications":{
            "enabled":true,"channels":["terminal"],"show_message":false
        }}))
        .unwrap();
        crate::profile_settings::activate(
            std::path::Path::new("proxy-test.lua"),
            "private",
            &profile,
        );
        let bytes = collect(&app);
        crate::profile_settings::clear();
        assert_eq!(*bytes.lock().unwrap(), b"\x1b]777;notify;Title;\x1b\\");
    }

    #[test]
    fn actual_proxy_capacity_and_shutdown_reject_terminal_without_extra_queue() {
        let app = TestApp::new(40, 8);
        let proxy = app.proxy();
        for _ in 0..PROXY_CAPACITY {
            proxy.post(|_| {}).unwrap();
        }
        let owner = owner();
        let publisher = Publisher::from(proxy);
        assert_eq!(publisher.terminal(intent(&owner)), Err(PublishError::Full));
        drop(app);
        assert_eq!(publisher.terminal(intent(&owner)), Err(PublishError::Closed));
    }
}
