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
