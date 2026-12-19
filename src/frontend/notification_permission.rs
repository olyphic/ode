//! Request macOS notification authorization only after the signed-in chat event loop starts.
#[cfg(all(feature = "desktop", target_os = "macos"))]
type Pending = std::rc::Rc<std::cell::RefCell<Option<tokio::task::JoinHandle<()>>>>;

#[cfg(all(feature = "desktop", target_os = "macos"))]
pub(super) struct PermissionTask(Pending);

#[cfg(all(feature = "desktop", target_os = "macos"))]
impl Drop for PermissionTask {
    fn drop(&mut self) {
        if let Some(task) = self.0.borrow_mut().take() {
            task.abort();
        }
    }
}

#[cfg(all(feature = "desktop", target_os = "macos"))]
pub(super) fn after_sign_in(
    app: &opentui::app::App,
    notifications: crate::config::Notifications,
) -> PermissionTask {
    let runtime = tokio::runtime::Handle::current();
    let pending: Pending = Default::default();
    let task = PermissionTask(pending.clone());
    // No unlocked settings or account store enter the task. The signed-in chat owns its guard.
    app.set_timeout(std::time::Duration::ZERO, move |cx| {

        let proxy = cx.app().proxy();
        *pending.borrow_mut() = Some(runtime.spawn(async move {
            let result = crate::desktop_notifications::service()
                .request_permission_once(&notifications).await;
            match result {
                Some(Ok(crate::desktop_notifications::NotificationPermission::Denied)) => {
                    let notice = crate::backend::model::BackendEvent::Notice(
                        "Desktop notifications are disabled in macOS. Use Open notification settings in Commands to enable Ode.".into());
                    if proxy.send(notice).is_err() {
                        tracing::debug!("Notification permission notice could not reach its chat.");
                    }
                },
                Some(Err(error)) => tracing::warn!(%error, "Could not prepare notification permission"),
                _ => {},
            }
        }));
    });
    task
}

pub(super) fn open_settings() -> Result<(), String> {
    #[cfg(all(feature = "desktop", target_os = "macos"))]
    {
        open::that_detached("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=io.github.rlcurrall.ode.notifications")
            .map_err(|_| "Could not open macOS notification settings.".to_owned())
    }
    #[cfg(not(all(feature = "desktop", target_os = "macos")))]
    Err("Notification settings are available through this command only on macOS.".into())
}
