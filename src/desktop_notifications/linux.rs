//! One session-bus connection owns delivery, subscriptions, and native ID generations.
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use unicode_segmentation::UnicodeSegmentation;
use zbus::message::Type;
use zbus::zvariant::Value;
use zbus::{Connection, MatchRule, MessageStream};

use super::{
    MAX_RECORDS,
    MAX_TOKEN_BYTES,
    NativeAdapter,
    NotificationId,
    NotificationPresentation,
    ResponseSink,
};

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = SERVICE;
const EARLY_LIMIT: usize = 64;

pub(super) fn adapter() -> Arc<dyn NativeAdapter> {
    Arc::new(Linux::default())
}

#[derive(Default)]
struct Linux {
    transport: Arc<Mutex<Option<Transport>>>,
}
struct Transport {
    commands: mpsc::Sender<Command>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}
enum Command {
    Show {
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Close {
        id: NotificationId,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

impl Linux {
    async fn sender(
        transport: &Mutex<Option<Transport>>,
        start: bool,
    ) -> Option<mpsc::Sender<Command>> {
        let mut current = transport.lock().await;
        if current.as_ref().is_some_and(|current| current.task.is_finished()) {
            *current = None;
        }
        if current.is_none() && start {
            let (commands, receiver) = mpsc::channel(64);
            let (stop, stopped) = watch::channel(false);
            let task = tokio::spawn(async move {
                if let Err(error) = drive(receiver, stopped).await {
                    tracing::warn!("Linux notification adapter stopped: {error}");
                }
            });
            *current = Some(Transport { commands, stop, task });
        }
        current.as_ref().map(|current| current.commands.clone())
    }
}

impl NativeAdapter for Linux {
    fn show(
        &self,
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
    ) -> BoxFuture<'static, Result<(), String>> {
        let transport = self.transport.clone();
        async move {
            let sender = Linux::sender(&transport, true)
                .await
                .ok_or("Linux notification service is unavailable.")?;
            let (reply, received) = oneshot::channel();
            sender
                .try_send(Command::Show { id, presentation, sink, reply })
                .map_err(|_| "Linux notification command queue is unavailable.".to_owned())?;
            received
                .await
                .map_err(|_| "Linux notification connection ended.".to_owned())?
        }
        .boxed()
    }
    fn close(&self, id: NotificationId) -> BoxFuture<'static, Result<(), String>> {
        let transport = self.transport.clone();
        async move {
            let Some(sender) = Linux::sender(&transport, false).await else {
                return Ok(());
            };
            let (reply, received) = oneshot::channel();
            sender
                .try_send(Command::Close { id, reply })
                .map_err(|_| "Linux notification close queue is unavailable.".to_owned())?;
            received
                .await
                .map_err(|_| "Linux notification connection ended.".to_owned())?
        }
        .boxed()
    }
    fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
        let transport = self.transport.clone();
        async move {
            let current = transport.lock().await.take();
            if let Some(mut current) = current {
                current.stop.send_replace(true);
                if tokio::time::timeout(Duration::from_secs(14), &mut current.task)
                    .await
                    .is_err()
                {
                    current.task.abort();
                    return Err("Linux notification shutdown timed out.".into());
                }
            }
            Ok(())
        }
        .boxed()
    }
}

#[derive(Clone)]
enum NativeSignal {
    Token(u32, String),
    Activate(u32),
    Closed(u32),
}
impl NativeSignal {
    fn id(&self) -> u32 {
        match self {
            Self::Token(id, _) | Self::Activate(id) | Self::Closed(id) => *id,
        }
    }
}
struct Entry {
    id: NotificationId,
    sink: ResponseSink,
    token: Option<String>,
}
struct Pending {
    id: NotificationId,
    sink: ResponseSink,
    reply: oneshot::Sender<Result<(), String>>,
    future: BoxFuture<'static, Result<u32, String>>,
    early: Vec<NativeSignal>,
    overflow: bool,
    cancelled: bool,
}

fn decode(message: &zbus::Message, owner: &str) -> Option<NativeSignal> {
    let header = message.header();
    if header.sender().map(|sender| sender.as_str()) != Some(owner) ||
        header.path().map(|path| path.as_str()) != Some(OBJECT) ||
        header.interface().map(|interface| interface.as_str()) != Some(INTERFACE)
    {
        return None;
    }
    match header.member()?.as_str() {
        "ActivationToken" => {
            let (id, token): (u32, String) = message.body().deserialize().ok()?;
            (token.len() <= MAX_TOKEN_BYTES).then_some(NativeSignal::Token(id, token))
        },
        "ActionInvoked" => {
            let (id, action): (u32, String) = message.body().deserialize().ok()?;
            (action == "default").then_some(NativeSignal::Activate(id))
        },
        "NotificationClosed" => {
            let (id, _): (u32, u32) = message.body().deserialize().ok()?;
            Some(NativeSignal::Closed(id))
        },
        _ => None,
    }
}

fn apply(signal: NativeSignal, entries: &mut HashMap<u32, Entry>) {
    let Some(entry) = entries.get_mut(&signal.id()) else {
        return;
    };
    match signal {
        NativeSignal::Token(_, token) => entry.token = Some(token),
        NativeSignal::Activate(_) => {
            entry.sink.activate(&entry.id, entry.token.take());
        },
        NativeSignal::Closed(_) => entry.sink.closed(&entry.id),
    }
}

/// Escape markup only where the daemon says it parses markup. Fit the escaped
/// text itself at grapheme boundaries so expanding ampersands cannot exceed bounds.
fn body_text(text: &str, markup: bool) -> String {
    let mut output = String::new();
    for grapheme in text.graphemes(true) {
        let bytes: usize = grapheme
            .chars()
            .map(|c| {
                if markup {
                    match c {
                        '&' => 5,
                        '<' | '>' => 4,
                        _ => c.len_utf8(),
                    }
                } else {
                    c.len_utf8()
                }
            })
            .sum();
        if output.len() + bytes > 8192 {
            break;
        }
        for c in grapheme.chars() {
            match (markup, c) {
                (true, '&') => output.push_str("&amp;"),
                (true, '<') => output.push_str("&lt;"),
                (true, '>') => output.push_str("&gt;"),
                _ => output.push(c),
            }
        }
    }
    output
}

async fn owner(connection: &Connection) -> Result<String, String> {
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &(SERVICE,),
        )
        .await
        .map_err(|_| "No desktop notification daemon is available.".to_owned())?;
    reply
        .body()
        .deserialize()
        .map_err(|_| "Notification daemon identity is invalid.".to_owned())
}

async fn close_native(connection: &Connection, owner: &str, id: u32) -> Result<(), String> {
    tokio::time::timeout(
        Duration::from_secs(2),
        connection.call_method(Some(owner), OBJECT, Some(INTERFACE), "CloseNotification", &(id,)),
    )
    .await
    .map_err(|_| "Native notification close timed out.".to_owned())?
    .map(|_| ())
    .map_err(|_| "Native notification close failed.".to_owned())
}

fn notify(
    connection: Connection,
    owner: String,
    presentation: NotificationPresentation,
    actions: bool,
    markup: bool,
) -> BoxFuture<'static, Result<u32, String>> {
    async move {
        let mut hints = HashMap::new();
        hints.insert("urgency", Value::from(1_u8));
        hints.insert("desktop-entry", Value::from("ode"));
        if let Some(sound) = presentation.sound_hint.as_deref() {
            hints.insert("sound-name", Value::from(sound));
        }
        let actions: Vec<&str> = if actions {
            vec!["default", "Open message"]
        } else {
            Vec::new()
        };
        let body = body_text(presentation.body.as_deref().unwrap_or(""), markup);
        let reply = tokio::time::timeout(
            Duration::from_secs(10),
            connection.call_method(
                Some(owner.as_str()),
                OBJECT,
                Some(INTERFACE),
                "Notify",
                &(
                    "ode",
                    0_u32,
                    "ode",
                    presentation.summary.as_str(),
                    body.as_str(),
                    actions,
                    hints,
                    -1_i32,
                ),
            ),
        )
        .await
        .map_err(|_| "Native notification delivery timed out.".to_owned())?
        .map_err(|_| "Native notification delivery failed.".to_owned())?;
        reply
            .body()
            .deserialize()
            .map_err(|_| "Native notification ID is invalid.".to_owned())
    }
    .boxed()
}

async fn drive(
    commands: mpsc::Receiver<Command>,
    stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let connection = Connection::session()
        .await
        .map_err(|_| "Could not connect to the desktop session bus.".to_owned())?;
    drive_connection(connection, commands, stop).await
}

async fn drive_connection(
    connection: Connection,
    mut commands: mpsc::Receiver<Command>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let daemon = owner(&connection).await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(daemon.as_str())
        .map_err(|_| "Invalid notification owner.".to_owned())?
        .path(OBJECT)
        .map_err(|_| "Invalid notification path.".to_owned())?
        .interface(INTERFACE)
        .map_err(|_| "Invalid notification interface.".to_owned())?
        .build();
    let mut signals = MessageStream::for_match_rule(rule, &connection, Some(64))
        .await
        .map_err(|_| "Could not subscribe to notification actions.".to_owned())?;
    let owner_rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender("org.freedesktop.DBus")
        .map_err(|_| "Invalid bus owner.".to_owned())?
        .path("/org/freedesktop/DBus")
        .map_err(|_| "Invalid bus path.".to_owned())?
        .interface("org.freedesktop.DBus")
        .map_err(|_| "Invalid bus interface.".to_owned())?
        .member("NameOwnerChanged")
        .map_err(|_| "Invalid owner signal.".to_owned())?
        .add_arg(SERVICE)
        .map_err(|_| "Invalid owner match.".to_owned())?
        .build();
    let mut owners = MessageStream::for_match_rule(owner_rule, &connection, Some(4))
        .await
        .map_err(|_| "Could not observe notification daemon changes.".to_owned())?;
    if owner(&connection).await? != daemon {
        return Err("Notification daemon changed during connection.".into());
    }
    let response = connection
        .call_method(Some(daemon.as_str()), OBJECT, Some(INTERFACE), "GetCapabilities", &())
        .await
        .map_err(|_| "Could not query notification capabilities.".to_owned())?;
    let capabilities: Vec<String> = response
        .body()
        .deserialize()
        .map_err(|_| "Invalid notification capabilities.".to_owned())?;
    let actions = capabilities.iter().any(|capability| capability == "actions");
    let markup = capabilities.iter().any(|capability| capability == "body-markup");
    let mut entries: HashMap<u32, Entry> = HashMap::new();
    let mut pending: Option<Pending> = None;
    let result = loop {
        if *stop.borrow() {
            break Ok(());
        }
        tokio::select! {
            biased;
            changed = stop.changed() => { if changed.is_err() || *stop.borrow() { break Ok(()); } }
            owner_message = owners.next() => {
                match owner_message {
                    Some(Ok(message)) => {
                        if let Ok((name, old, new)) = message.body().deserialize::<(String, String, String)>()
                            && name == SERVICE && old == daemon && new != daemon
                        {
                            break Err("Notification daemon restarted.".into());
                        }
                    }
                    _ => break Err("Notification daemon owner stream ended.".into()),
                }
            }
            message = signals.next() => {
                match message {
                    Some(Ok(message)) => if let Some(signal) = decode(&message, &daemon) {
                        if entries.contains_key(&signal.id()) { apply(signal, &mut entries); }
                        else if let Some(pending) = pending.as_mut() {
                            if pending.early.len() < EARLY_LIMIT { pending.early.push(signal); }
                            else { pending.overflow = true; }
                        }
                    },
                    _ => break Err("Notification action stream ended.".into()),
                }
            }
            response = async { pending.as_mut().expect("guarded pending notification").future.as_mut().await }, if pending.is_some() => {
                let sent = pending.take().expect("completed notification request");
                match response {
                    Ok(native_id) if native_id != 0 => {
                        if let Some(previous) = entries.remove(&native_id) {
                            // Never overwrite ownership when a daemon reuses a live ID.
                            previous.sink.closed(&previous.id);
                            sent.sink.failed(&sent.id);
                            let _ = close_native(&connection, &daemon, native_id).await;
                            let _ = sent.reply.send(Err("Notification daemon reused an owned notification ID.".into()));
                        } else if sent.cancelled || sent.overflow || sent.reply.is_closed() || entries.len() >= MAX_RECORDS {
                            let _ = close_native(&connection, &daemon, native_id).await;
                            let _ = sent.reply.send(Err("Notification was cancelled before native admission.".into()));
                        } else {
                            entries.insert(native_id, Entry { id: sent.id, sink: sent.sink, token: None });
                            for signal in sent.early.into_iter().filter(|signal| signal.id() == native_id) { apply(signal, &mut entries); }
                            let _ = sent.reply.send(Ok(()));
                        }
                    }
                    _ => { let _ = sent.reply.send(Err("Native notification delivery failed.".into())); }
                }
            }
            command = commands.recv() => match command {
                Some(Command::Show { id, presentation, sink, reply }) => {
                    if pending.is_some() { let _ = reply.send(Err("A native notification is already pending.".into())); }
                    else { pending = Some(Pending { id, sink, reply, future: notify(connection.clone(), daemon.clone(), presentation, actions, markup), early: Vec::new(), overflow: false, cancelled: false }); }
                }
                Some(Command::Close { id, reply }) => {
                    if let Some(sent) = pending.as_mut().filter(|sent| sent.id == id) { sent.cancelled = true; }
                    let native = entries.iter().find_map(|(native, entry)| (entry.id == id).then_some(*native));
                    let result = if let Some(native) = native {
                        entries.remove(&native);
                        close_native(&connection, &daemon, native).await
                    } else { Ok(()) };
                    let _ = reply.send(result);
                }
                None => break Ok(()),
            },
        }
    };
    for entry in entries.values() {
        entry.sink.closed(&entry.id);
    }
    let known_closes = async {
        let closes = entries.keys().map(|id| close_native(&connection, &daemon, *id));
        let _ =
            tokio::time::timeout(Duration::from_secs(2), futures::future::join_all(closes)).await;
    };
    let pending_close = async {
        if let Some(mut sent) = pending {
            // Notify itself has a ten-second deadline. Preserve that entire budget:
            // a legitimate delayed reply still gives us an ID we can withdraw.
            // A daemon withholding its reply beyond that budget remains best effort.
            if let Ok(Ok(native_id)) =
                tokio::time::timeout(Duration::from_secs(10), &mut sent.future).await
            {
                let _ = close_native(&connection, &daemon, native_id).await;
            }
            sent.sink.failed(&sent.id);
            let _ = sent.reply.send(Err("Notification connection retired.".into()));
        }
    };
    tokio::join!(known_closes, pending_close);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previews_escape_markup_and_bound_expansion_without_splitting_graphemes() {
        assert_eq!(body_text("<b>one & two</b>", true), "&lt;b&gt;one &amp; two&lt;/b&gt;");
        assert_eq!(body_text("<b>literal</b>", false), "<b>literal</b>");
        let body = body_text(&"&".repeat(9000), true);
        assert!(body.len() <= 8192);
        assert_eq!(body.len() % 5, 0);
        let body = body_text(&"👨‍👩‍👧‍👦".repeat(1000), false);
        assert!(body.len() <= 8192);
        assert_eq!(body.graphemes(true).count() * "👨‍👩‍👧‍👦".len(), body.len());
    }
}

#[cfg(test)]
mod protocol_tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command as ProcessCommand, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex as StdMutex, Weak};
    use std::time::SystemTime;

    use zbus::object_server::SignalEmitter;

    use super::*;

    struct PrivateBus(Child);
    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn private_bus() -> Option<(PrivateBus, String)> {
        let mut child = match ProcessCommand::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped private notification bus test: dbus-daemon unavailable");
                return None;
            },
            Err(error) => panic!("private notification bus failed: {error}"),
        };
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        assert!(!address.trim().is_empty());
        Some((PrivateBus(child), address.trim().into()))
    }

    #[derive(Clone)]
    struct Daemon {
        runtime: tokio::runtime::Handle,
        next: Arc<AtomicU32>,
        entered: Arc<tokio::sync::Semaphore>,
        closed: Arc<StdMutex<Vec<u32>>>,
    }
    impl Default for Daemon {
        fn default() -> Self {
            Self {
                runtime: tokio::runtime::Handle::current(),
                next: Arc::new(AtomicU32::new(0)),
                entered: Arc::new(tokio::sync::Semaphore::new(0)),
                closed: Arc::new(StdMutex::new(Vec::new())),
            }
        }
    }
    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Daemon {
        fn get_capabilities(&self) -> Vec<&str> {
            vec!["actions", "body"]
        }
        #[allow(clippy::too_many_arguments)] // The freedesktop Notify wire signature.
        async fn notify(
            &self,
            _app: &str,
            _replaces: u32,
            _icon: &str,
            summary: &str,
            _body: &str,
            _actions: Vec<String>,
            _hints: HashMap<String, zbus::zvariant::OwnedValue>,
            _expires: i32,
            #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        ) -> u32 {
            let id = if summary == "collision" {
                1
            } else {
                self.next.fetch_add(1, Ordering::Relaxed) + 1
            };
            self.entered.add_permits(1);
            if summary == "delayed" {
                self.runtime
                    .spawn(async { tokio::time::sleep(Duration::from_secs(3)).await })
                    .await
                    .unwrap();
            } else if summary == "early" {
                Self::activation_token(&emitter, id, "test-activation-token")
                    .await
                    .unwrap();
                Self::action_invoked(&emitter, id, "default").await.unwrap();
                Self::notification_closed(&emitter, id, 2).await.unwrap();
            }
            id
        }
        fn close_notification(&self, id: u32) {
            self.closed.lock().unwrap().push(id);
        }
        #[zbus(signal)]
        async fn activation_token(
            emitter: &SignalEmitter<'_>,
            id: u32,
            token: &str,
        ) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn action_invoked(
            emitter: &SignalEmitter<'_>,
            id: u32,
            action: &str,
        ) -> zbus::Result<()>;
        #[zbus(signal)]
        async fn notification_closed(
            emitter: &SignalEmitter<'_>,
            id: u32,
            reason: u32,
        ) -> zbus::Result<()>;
    }

    fn presentation(summary: &str) -> NotificationPresentation {
        NotificationPresentation {
            summary: summary.into(),
            body: None,
            sound_hint: None,
            expires_at: SystemTime::now() + Duration::from_secs(60),
        }
    }

    #[tokio::test]
    async fn shutdown_withdraws_known_and_three_second_late_notify_ids() {
        let Some((_bus, address)) = private_bus() else {
            return;
        };
        let daemon = Daemon::default();
        let server = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .name(SERVICE)
            .unwrap()
            .serve_at(OBJECT, daemon.clone())
            .unwrap()
            .build()
            .await
            .unwrap();
        let connection = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let (commands, receiver) = mpsc::channel(4);
        let (stop, stopped) = watch::channel(false);
        let driver = tokio::spawn(drive_connection(connection, receiver, stopped));
        let (reply, result) = oneshot::channel();
        commands
            .send(Command::Show {
                id: NotificationId::random().unwrap(),
                presentation: presentation("known"),
                sink: ResponseSink(Weak::new()),
                reply,
            })
            .await
            .unwrap();
        result.await.unwrap().unwrap();
        daemon.entered.acquire().await.unwrap().forget();
        let (reply, result) = oneshot::channel();
        commands
            .send(Command::Show {
                id: NotificationId::random().unwrap(),
                presentation: presentation("delayed"),
                sink: ResponseSink(Weak::new()),
                reply,
            })
            .await
            .unwrap();
        daemon.entered.acquire().await.unwrap().forget();
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(6), driver)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(result.await.unwrap().is_err());
        let mut ids = daemon.closed.lock().unwrap().clone();
        ids.sort_unstable();
        assert_eq!(ids, [1, 2]);
        drop(server);
    }
    fn admitted(service: &super::super::Service) -> NotificationId {
        use super::super::{AccountIdentity, NotificationTarget, Record, ThreadScope};
        let id = NotificationId::random().unwrap();
        service.0.state().records.insert(id.clone(), Record {
            target: NotificationTarget {
                account: AccountIdentity {
                    registry: "/synthetic/test".into(),
                    account_id: "test".into(),
                },
                room: "!synthetic:example.org".try_into().unwrap(),
                event: None,
                thread: ThreadScope::Main,
            },
            presentation: None,
            expires: std::time::Instant::now() + Duration::from_secs(60),
            sequence: 1,
            activated: false,
            closing: false,
            completion: None,
        });
        id
    }

    #[tokio::test]
    async fn signals_before_notify_reply_keep_token_and_accepted_click_after_close() {
        let Some((_bus, address)) = private_bus() else {
            return;
        };
        let daemon = Daemon::default();
        let _server = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .name(SERVICE)
            .unwrap()
            .serve_at(OBJECT, daemon)
            .unwrap()
            .build()
            .await
            .unwrap();
        let connection = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let service = super::super::Service::with_adapter(adapter());
        let id = admitted(&service);
        let (commands, receiver) = mpsc::channel(4);
        let (stop, stopped) = watch::channel(false);
        let driver = tokio::spawn(drive_connection(connection, receiver, stopped));
        let (reply, result) = oneshot::channel();
        commands
            .send(Command::Show {
                id: id.clone(),
                presentation: presentation("early"),
                sink: service.sink(),
                reply,
            })
            .await
            .unwrap();
        result.await.unwrap().unwrap();
        let pending = service
            .peek_pending()
            .expect("click must survive native close before Notify reply");
        assert_eq!(pending.notification_id, id);
        assert_eq!(pending.activation_token.as_deref(), Some("test-activation-token"));
        assert!(!service.sink().activate(&id, None));
        stop.send_replace(true);
        driver.await.unwrap().unwrap();
        assert!(service.peek_pending().is_some());
    }

    #[tokio::test]
    async fn reused_native_id_retires_both_owners_without_routing_a_click() {
        let Some((_bus, address)) = private_bus() else {
            return;
        };
        let daemon = Daemon::default();
        let _server = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .name(SERVICE)
            .unwrap()
            .serve_at(OBJECT, daemon.clone())
            .unwrap()
            .build()
            .await
            .unwrap();
        let connection = zbus::connection::Builder::address(address.as_str())
            .unwrap()
            .build()
            .await
            .unwrap();
        let service = super::super::Service::with_adapter(adapter());
        let first = admitted(&service);
        let second = admitted(&service);
        let (commands, receiver) = mpsc::channel(4);
        let (stop, stopped) = watch::channel(false);
        let driver = tokio::spawn(drive_connection(connection, receiver, stopped));
        for (id, summary, expected_success) in
            [(&first, "known", true), (&second, "collision", false)]
        {
            let (reply, result) = oneshot::channel();
            commands
                .send(Command::Show {
                    id: id.clone(),
                    presentation: presentation(summary),
                    sink: service.sink(),
                    reply,
                })
                .await
                .unwrap();
            assert_eq!(result.await.unwrap().is_ok(), expected_success);
        }
        assert!(!service.sink().activate(&first, None));
        assert!(!service.sink().activate(&second, None));
        assert!(service.peek_pending().is_none());
        assert_eq!(*daemon.closed.lock().unwrap(), [1]);
        stop.send_replace(true);
        driver.await.unwrap().unwrap();
    }
}
