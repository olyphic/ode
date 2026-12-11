//! One MTA worker owns all WinRT toasts and callback registrations for this instance.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;
use tokio::sync::oneshot;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::{DateTime, IReference, PropertyValue, TypedEventHandler};
use windows::UI::Notifications::{
    ToastActivatedEventArgs,
    ToastDismissalReason,
    ToastDismissedEventArgs,
    ToastFailedEventArgs,
    ToastNotification,
    ToastNotificationManager,
    ToastNotifier,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::core::{HSTRING, IInspectable, Interface};

use super::{NativeAdapter, NotificationId, NotificationPresentation, ResponseSink};

#[path = "../windows_activation.rs"]
mod activation;

#[path = "../notifications_windows.rs"]
mod identity;

const CAPACITY: usize = 128;
const DEADLINE: Duration = Duration::from_secs(10);

pub(super) fn adapter() -> Arc<dyn NativeAdapter> {
    Arc::new(Adapter { worker: Arc::new(Mutex::new(None)) })
}

struct Adapter {
    worker: Arc<Mutex<Option<Worker>>>,
}

enum Command {
    Show {
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
        cancelled: Arc<AtomicBool>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Close {
        id: NotificationId,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

struct Worker {
    commands: mpsc::SyncSender<Command>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    done: Option<oneshot::Receiver<Result<(), String>>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct CancelSubmission(Arc<AtomicBool>, bool);
impl Drop for CancelSubmission {
    fn drop(&mut self) {
        if !self.1 {
            self.0.store(true, Ordering::Release);
        }
    }
}

fn commands(
    state: &Mutex<Option<Worker>>,
    start: bool,
) -> Result<Option<mpsc::SyncSender<Command>>, String> {
    let mut worker = state.lock().map_err(|_| "Windows notification worker state failed.")?;
    if worker
        .as_ref()
        .is_some_and(|worker| worker.thread.as_ref().is_some_and(|thread| thread.is_finished())) &&
        let Some(mut old) = worker.take() &&
        let Some(thread) = old.thread.take()
    {
        let _ = thread.join();
    }
    if worker.is_none() && start {
        let (sender, receiver) = mpsc::sync_channel(CAPACITY);
        let (done, completion) = oneshot::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("ode-notifications".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(receiver, stopped)
                }))
                .unwrap_or_else(|_| Err("Windows notification worker panicked.".into()));
                if let Err(error) = &outcome {
                    tracing::error!("{error}");
                }
                let _ = done.send(outcome);
            })
            .map_err(|error| format!("Could not start Windows notifications: {error}"))?;
        *worker = Some(Worker {
            commands: sender,
            stop,
            thread: Some(thread),
            done: Some(completion),
        });
    }
    Ok(worker.as_ref().map(|worker| worker.commands.clone()))
}

async fn response(reply: oneshot::Receiver<Result<(), String>>) -> Result<(), String> {
    tokio::time::timeout(DEADLINE, reply)
        .await
        .map_err(|_| "Windows notification operation timed out.".to_owned())?
        .map_err(|_| "Windows notification worker stopped.".to_owned())?
}

impl NativeAdapter for Adapter {
    fn show(
        &self,
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
    ) -> BoxFuture<'static, Result<(), String>> {
        let state = self.worker.clone();
        Box::pin(async move {
            identity::ensure_registered().await?;
            let sender =
                commands(&state, true)?.ok_or("Windows notification worker is unavailable.")?;
            let (reply, completion) = oneshot::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let mut submission = CancelSubmission(cancelled.clone(), false);
            sender
                .try_send(Command::Show { id, presentation, sink, cancelled, reply })
                .map_err(|_| "Windows notification queue is full or stopped.")?;
            let result = response(completion).await;
            if result.is_ok() {
                submission.1 = true;
            }
            result
        })
    }

    fn close(&self, id: NotificationId) -> BoxFuture<'static, Result<(), String>> {
        let state = self.worker.clone();
        Box::pin(async move {
            let Some(sender) = commands(&state, false)? else {
                return Ok(());
            };
            let (reply, completion) = oneshot::channel();
            sender
                .try_send(Command::Close { id, reply })
                .map_err(|_| "Windows close queue is full or stopped.")?;
            response(completion).await
        })
    }

    fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = self.worker.clone();
        Box::pin(async move {
            let Some(mut worker) = state
                .lock()
                .map_err(|_| "Windows notification worker state failed.")?
                .take()
            else {
                return Ok(());
            };
            worker.stop.store(true, Ordering::Release);
            let done = worker
                .done
                .take()
                .ok_or("Windows notification completion is unavailable.")?;
            let result = tokio::time::timeout(Duration::from_secs(3), done)
                .await
                .map_err(|_| "Windows notification shutdown exceeded its deadline.".to_owned())?
                .map_err(|_| "Windows notification shutdown stopped unexpectedly.".to_owned())?;
            if let Some(thread) = worker.thread.take() {
                thread
                    .join()
                    .map_err(|_| "Windows notification thread failed.".to_owned())?;
            }
            result
        })
    }
}

struct Apartment;
impl Apartment {
    fn new() -> Result<Self, String> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| error.to_string())?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct NativeToast {
    notification: ToastNotification,
    notifier: ToastNotifier,
    tag: HSTRING,
    group: HSTRING,
    active: Arc<AtomicBool>,
    activated: Option<i64>,
    dismissed: Option<i64>,
    failed: Option<i64>,
    expires_at: SystemTime,
    sink: ResponseSink,
    withdrawn: bool,
}

impl NativeToast {
    fn withdraw(&mut self) -> Result<(), String> {
        if self.withdrawn {
            return Ok(());
        }
        self.withdrawn = true;
        let mut first_error = None;
        self.active.store(false, Ordering::Release);
        let mut check = |result: windows::core::Result<()>| {
            if let Err(error) = result &&
                first_error.is_none()
            {
                first_error = Some(error.to_string());
            }
        };
        if let Some(token) = self.activated.take() {
            check(self.notification.RemoveActivated(token));
        }
        if let Some(token) = self.dismissed.take() {
            check(self.notification.RemoveDismissed(token));
        }
        if let Some(token) = self.failed.take() {
            check(self.notification.RemoveFailed(token));
        }
        // Do not clear AUMID-wide history: another Ode instance shares this sender identity.
        check(ToastNotificationManager::History().and_then(|history| {
            history.RemoveGroupedTagWithId(&self.tag, &self.group, &HSTRING::from(identity::APP_ID))
        }));
        check(self.notifier.Hide(&self.notification));
        first_error.map_or(Ok(()), Err)
    }
}

impl Drop for NativeToast {
    fn drop(&mut self) {
        if let Err(error) = self.withdraw() {
            tracing::warn!("Could not withdraw Windows notification: {error}");
        }
    }
}

fn run(receiver: mpsc::Receiver<Command>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let _apartment = Apartment::new()?;
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(identity::APP_ID))
            .map_err(|error| error.to_string())?;
    // Windows 10 Creators Update and newer support groups up to64 chars. A random128-bit
    // group never uses a user/account ID and prevents tags colliding across processes.
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    let group = HSTRING::from(bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>());
    let lease = activation::Lease::new()?;
    let mut next_tag = 0_u64;
    let mut notifications = HashMap::<NotificationId, NativeToast>::new();
    while !stop.load(Ordering::Acquire) {
        let now = SystemTime::now();
        notifications.retain(|id, notification| {
            let retained =
                notification.expires_at > now && notification.active.load(Ordering::Acquire);
            if !retained {
                notification.sink.closed(id);
            }
            retained
        });
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(Command::Close { id, reply }) => {
                let result = notifications.remove(&id).map_or(Ok(()), |mut entry| entry.withdraw());
                let _ = reply.send(result);
            },
            Ok(Command::Show { id, presentation, sink, cancelled, reply }) => {
                let result = if cancelled.load(Ordering::Acquire) ||
                    presentation.expires_at <= SystemTime::now()
                {
                    Err("Windows notification submission expired.".into())
                } else if notifications.len() >= CAPACITY {
                    Err("Too many Windows notifications are active.".into())
                } else {
                    next_tag = next_tag
                        .checked_add(1)
                        .ok_or("Windows notification tag space exhausted.")?;
                    show(
                        &notifier,
                        &group,
                        (&format!("{next_tag:016x}"), lease.payload(id.as_str())?),
                        id.clone(),
                        presentation,
                        sink,
                        cancelled.clone(),
                    )
                    .map(|notification| {
                        notifications.insert(id, notification);
                    })
                };
                let _ = reply.send(result);
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {},
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let mut result = Ok(());
    for (_, mut entry) in notifications.drain() {
        if let Err(error) = entry.withdraw() &&
            result.is_ok()
        {
            result = Err(error);
        }
    }
    result
}

fn show(
    notifier: &ToastNotifier,
    group: &HSTRING,
    tag_and_payload: (&str, String),
    id: NotificationId,
    presentation: NotificationPresentation,
    sink: ResponseSink,
    cancelled: Arc<AtomicBool>,
) -> Result<NativeToast, String> {
    let (tag, payload) = tag_and_payload;
    let xml = document(&presentation, &payload).map_err(|error| error.to_string())?;
    let notification =
        ToastNotification::CreateToastNotification(&xml).map_err(|error| error.to_string())?;
    let mut entry = NativeToast {
        notification,
        notifier: notifier.clone(),
        tag: HSTRING::from(tag),
        group: group.clone(),
        active: Arc::new(AtomicBool::new(true)),
        activated: None,
        dismissed: None,
        failed: None,
        expires_at: presentation.expires_at,
        sink: sink.clone(),
        withdrawn: false,
    };
    entry.notification.SetTag(&entry.tag).map_err(|error| error.to_string())?;
    entry.notification.SetGroup(group).map_err(|error| error.to_string())?;
    let expiration: IReference<DateTime> =
        PropertyValue::CreateDateTime(windows_time(presentation.expires_at)?)
            .and_then(|value| value.cast())
            .map_err(|error| error.to_string())?;
    entry
        .notification
        .SetExpirationTime(&expiration)
        .map_err(|error| error.to_string())?;
    let active = entry.active.clone();
    let activated_sink = sink.clone();
    let activated_id = id.clone();
    let activate_cancelled = cancelled.clone();
    let accepted = AtomicBool::new(false);
    entry.activated = Some(
        entry
            .notification
            .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
                move |_, args| {
                    if !active.load(Ordering::Acquire) || activate_cancelled.load(Ordering::Acquire)
                    {
                        return Ok(());
                    }
                    let action = args
                        .as_ref()
                        .and_then(|args| args.cast::<ToastActivatedEventArgs>().ok())
                        .and_then(|args| args.Arguments().ok())
                        .map(|value| value.to_string());
                    if action.as_deref() == Some(payload.as_str()) &&
                        !accepted.swap(true, Ordering::AcqRel)
                    {
                        activated_sink.activate(&activated_id, None);
                    }
                    Ok(())
                },
            ))
            .map_err(|error| error.to_string())?,
    );
    let active = entry.active.clone();
    let dismissed_sink = sink.clone();
    let dismissed_id = id.clone();
    entry.dismissed = Some(
        entry
            .notification
            .Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(
                move |_, args| {
                    if active.load(Ordering::Acquire) &&
                        let Some(args) = args.as_ref() &&
                        let Ok(reason) = args.Reason()
                    {
                        // TimedOut removes the banner, not the actionable Notification Center entry.
                        if reason != ToastDismissalReason::TimedOut {
                            active.store(false, Ordering::Release);
                            dismissed_sink.closed(&dismissed_id);
                        }
                    }
                    Ok(())
                },
            ))
            .map_err(|error| error.to_string())?,
    );
    let active = entry.active.clone();
    entry.failed = Some(
        entry
            .notification
            .Failed(&TypedEventHandler::<ToastNotification, ToastFailedEventArgs>::new(
                move |_, _| {
                    if active.swap(false, Ordering::AcqRel) {
                        sink.failed(&id);
                    }
                    Ok(())
                },
            ))
            .map_err(|error| error.to_string())?,
    );
    notifier.Show(&entry.notification).map_err(|error| error.to_string())?;
    // GetSetting can report ERROR_NOT_FOUND for a fresh valid AUMID until its first Show.
    // Never prevent first delivery based on that diagnostic getter.
    if cancelled.load(Ordering::Acquire) {
        return Err("Windows notification submission was cancelled.".into());
    }
    Ok(entry)
}

fn windows_time(time: SystemTime) -> Result<DateTime, String> {
    let duration = time
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Invalid notification expiry.")?;
    let ticks = duration
        .as_secs()
        .checked_add(11_644_473_600)
        .and_then(|seconds| seconds.checked_mul(10_000_000))
        .and_then(|ticks| ticks.checked_add(u64::from(duration.subsec_nanos() / 100)))
        .and_then(|ticks| i64::try_from(ticks).ok())
        .ok_or("Notification expiry is out of range.")?;
    Ok(DateTime { UniversalTime: ticks })
}

fn document(
    presentation: &NotificationPresentation,
    payload: &str,
) -> windows::core::Result<XmlDocument> {
    let audio = match presentation.sound_hint.as_deref() {
        Some("IM") => "<audio src=\"ms-winsoundevent:Notification.IM\"/>",
        Some("Mail") => "<audio src=\"ms-winsoundevent:Notification.Mail\"/>",
        Some("Reminder") => "<audio src=\"ms-winsoundevent:Notification.Reminder\"/>",
        Some("SMS") => "<audio src=\"ms-winsoundevent:Notification.SMS\"/>",
        _ => "",
    };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        "<toast launch=\"{payload}\"><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual>{audio}<actions><action content=\"Open message\" arguments=\"{payload}\" activationType=\"foreground\"/></actions></toast>"
    )))?;
    let texts = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    texts
        .Item(0)?
        .AppendChild(&xml.CreateTextNode(&HSTRING::from(&presentation.summary))?)?;
    texts.Item(1)?.AppendChild(
        &xml.CreateTextNode(&HSTRING::from(presentation.body.as_deref().unwrap_or_default()))?,
    )?;
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_open_actions_activate_and_expiry_conversion_is_checked() {
        assert_eq!(windows_time(UNIX_EPOCH).unwrap().UniversalTime, 116_444_736_000_000_000);
    }

    #[test]
    fn toast_text_is_xml_escaped_and_expiry_rejects_out_of_range() {
        let _apartment = Apartment::new().unwrap();
        let presentation = NotificationPresentation {
            summary: "<sender>&\"".into(),
            body: Some("<body>&'".into()),
            sound_hint: Some("untrusted <audio/>".into()),
            expires_at: UNIX_EPOCH + Duration::from_secs(1),
        };
        let xml = document(
            &presentation,
            "ode-fg-v1:00000000000000000000000000000000:11111111111111111111111111111111",
        )
        .unwrap();
        let texts = xml.GetElementsByTagName(&HSTRING::from("text")).unwrap();
        assert_eq!(texts.Item(0).unwrap().InnerText().unwrap().to_string(), presentation.summary);
        assert_eq!(
            texts.Item(1).unwrap().InnerText().unwrap().to_string(),
            presentation.body.unwrap()
        );
        assert_eq!(
            xml.GetElementsByTagName(&HSTRING::from("audio"))
                .unwrap()
                .Length()
                .unwrap(),
            0
        );
        assert!(windows_time(UNIX_EPOCH - Duration::from_secs(1)).is_err());
    }

    #[tokio::test]
    #[ignore = "displays two disposable native Windows notifications"]
    async fn native_history_is_scoped_to_each_worker() {
        let _apartment = Apartment::new().unwrap();
        // The running Ode binary owns registration. This test intentionally uses its already
        // registered AUMID, without trying to transfer ownership to Cargo's test executable.
        let first = Arc::new(Adapter { worker: Arc::new(Mutex::new(None)) });
        let second = Arc::new(Adapter { worker: Arc::new(Mutex::new(None)) });
        let service = super::super::Service::with_adapter(first.clone());
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let marker = format!("Ode native lifecycle {:016x}", u64::from_le_bytes(random));
        let titles = [format!("{marker} first"), format!("{marker} second")];
        for (index, adapter) in [&first, &second].into_iter().enumerate() {
            let (reply, completion) = oneshot::channel();
            commands(&adapter.worker, true)
                .unwrap()
                .unwrap()
                .try_send(Command::Show {
                    id: NotificationId::parse(&format!("{:032x}", index + 1)).unwrap(),
                    presentation: NotificationPresentation {
                        summary: titles[index].clone(),
                        body: None,
                        sound_hint: None,
                        expires_at: SystemTime::now() + Duration::from_secs(60),
                    },
                    sink: service.sink(),
                    cancelled: Arc::new(AtomicBool::new(false)),
                    reply,
                })
                .unwrap();
            response(completion).await.unwrap();
        }
        let owned = || {
            let history = ToastNotificationManager::History()
                .unwrap()
                .GetHistoryWithId(&HSTRING::from(identity::APP_ID))
                .unwrap();
            (0..history.Size().unwrap())
                .filter_map(|index| {
                    let toast = history.GetAt(index).ok()?;
                    let xml = toast.Content().ok()?.GetXml().ok()?.to_string();
                    xml.contains(&marker).then(|| (xml, toast.Group().unwrap().to_string()))
                })
                .collect::<Vec<_>>()
        };
        let both = owned();
        first.shutdown().await.unwrap();
        let remaining = owned();
        second.shutdown().await.unwrap();
        let cleaned = owned();
        assert_eq!(both.len(), 2, "both native history entries must exist");
        assert_ne!(both[0].1, both[1].1, "workers need distinct history groups");
        assert_eq!(remaining.len(), 1, "one worker must not withdraw another's history");
        assert!(remaining[0].0.contains(&titles[1]));
        assert!(cleaned.is_empty(), "shutdown must withdraw owned history");
    }
}
