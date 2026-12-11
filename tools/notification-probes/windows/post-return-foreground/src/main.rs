#![windows_subsystem = "windows"]
#![allow(non_snake_case)]
use std::{ffi::c_void, fs::OpenOptions, io::Write, path::PathBuf, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use windows::{core::{implement, BOOL, GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, Ref, w}, Data::Xml::Dom::XmlDocument, Foundation::TypedEventHandler, UI::Notifications::{ToastActivatedEventArgs, ToastNotification, ToastNotificationManager}, Win32::{Foundation::{HWND, LPARAM, LRESULT, WPARAM}, System::{Com::{CoRegisterClassObject, CoRevokeClassObject, IClassFactory, IClassFactory_Impl, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE}, LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId, WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED}}, UI::{Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA}, WindowsAndMessaging::*}}};
struct State { session: String, receiver: u32, log: Mutex<PathBuf>, clicked: AtomicBool, finished: AtomicBool }
impl State {
 fn app(&self)->String {format!("Ode.NotificationProbe.{}",self.session)}
 fn clsid(&self)->GUID {GUID::from_u128(u128::from_str_radix(&self.session,16).unwrap())}
 fn log(&self, event: &str) { if let Ok(path)=self.log.lock() {if let Ok(mut file)=OpenOptions::new().create(true).append(true).open(&*path) {let _=writeln!(file,"ms={} pid={} tid={} {event}",SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis(),std::process::id(),unsafe{GetCurrentThreadId()});}} }
 fn marker(&self,suffix:&str)->PathBuf {self.log.lock().unwrap().with_extension(suffix)}
}
#[implement(INotificationActivationCallback)] struct Callback(Arc<State>);
impl INotificationActivationCallback_Impl for Callback_Impl {
 fn Activate(&self,app:&PCWSTR,args:&PCWSTR,_:*const NOTIFICATION_USER_INPUT_DATA,count:u32)->windows::core::Result<()> {
  let app=unsafe{app.to_string()}?; let args=unsafe{args.to_string()}?;
  self.0.log(&format!("COM_ENTRY app={app} args={args} count={count}"));
  if app==self.0.app() && args=="open-message" {
   let grant=unsafe{AllowSetForegroundWindow(self.0.receiver)};
   self.0.log(&format!("COM_GRANT receiver={} result={grant:?}",self.0.receiver));
  }
  // This is the final instruction before returning S_OK. No SFW, restore, IPC or second grant.
  self.0.log("COM_RETURN_S_OK"); Ok(())
 }
}
#[implement(IClassFactory)] struct Factory(Arc<State>);
impl IClassFactory_Impl for Factory_Impl {
 fn CreateInstance(&self,outer:Ref<IUnknown>,iid:*const GUID,output:*mut *mut c_void)->windows::core::Result<()> {
  if iid.is_null()||output.is_null(){return Err(HRESULT(0x80004003u32 as i32).into())}
  unsafe{*output=std::ptr::null_mut()}; if outer.as_ref().is_some(){return Err(HRESULT(0x80040110u32 as i32).into())}
  self.0.log(&format!("FACTORY iid={:?}",unsafe{*iid}));
  let callback:INotificationActivationCallback=Callback(self.0.clone()).into();
  if unsafe{*iid}==self.0.clsid() || unsafe{*iid}==IUnknown::IID {unsafe{*output=callback.into_raw()};Ok(())}else{unsafe{callback.query(iid,output)}.ok()}
 }
 fn LockServer(&self,_:BOOL)->windows::core::Result<()>{Ok(())}
}
unsafe extern "system" fn wndproc(hwnd:HWND,msg:u32,w:WPARAM,l:LPARAM)->LRESULT {unsafe{DefWindowProcW(hwnd,msg,w,l)}}
fn run()->Result<(),Box<dyn std::error::Error>> {
 let args:Vec<_>=std::env::args().collect();
 if args.len()!=5 || !matches!(args[1].as_str(),"--listen"|"--receive") {return Err("--receive HEX32 own|DECIMAL_HWND|headless-DECIMAL_HWND LOG or --listen HEX32 RECEIVER_PID LOG".into())}
 if args[2].len()!=32||!args[2].bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c)){return Err("invalid session".into())}
 let state=Arc::new(State{session:args[2].clone(),receiver:if args[1]=="--listen"{args[3].parse()?}else{std::process::id()},log:Mutex::new(args[4].clone().into()),clicked:AtomicBool::new(false),finished:AtomicBool::new(false)});
 unsafe{RoInitialize(RO_INIT_MULTITHREADED)}?;
 let result=if args[1]=="--listen" {server(state.clone())}else{receiver(state.clone(),&args[3])};
 if let Err(ref error)=result{state.log(&format!("ERROR {error}"));}
 unsafe{RoUninitialize()}; result
}
fn server(state:Arc<State>)->Result<(),Box<dyn std::error::Error>> {
 let factory:IClassFactory=Factory(state.clone()).into();
 let cookie=unsafe{CoRegisterClassObject(&state.clsid(),&factory,CLSCTX_LOCAL_SERVER,REGCLS_MULTIPLEUSE)}?;
 state.log(&format!("SERVER_READY cookie={cookie} receiver={}",state.receiver));
 std::fs::write(state.marker("server-ready"),b"ready")?;
 let start=Instant::now();while start.elapsed()<Duration::from_secs(90)&&!state.marker("stop").exists(){std::thread::sleep(Duration::from_millis(20))}
 unsafe{CoRevokeClassObject(cookie)}?;state.log("SERVER_STOPPED");Ok(())
}
fn receiver(state:Arc<State>,mode:&str)->Result<(),Box<dyn std::error::Error>> {
 let headless=mode.starts_with("headless-");
 let window=if headless { HWND::default() } else {
  let instance=unsafe{GetModuleHandleW(None)}?;
  let class=w!("OdePostReturnForegroundProbe");
  let wc=WNDCLASSW{lpfnWndProc:Some(wndproc),hInstance:instance.into(),lpszClassName:class,..Default::default()};
  if unsafe{RegisterClassW(&wc)}==0{return Err("RegisterClassW failed".into())}
  unsafe{CreateWindowExW(WINDOW_EX_STYLE::default(),class,w!("Ode post-return foreground receiver"),WS_OVERLAPPEDWINDOW|WS_VISIBLE,120,120,650,250,None,None,Some(instance.into()),None)}?
 };
 let target=if mode=="own"{window}else{HWND(mode.strip_prefix("headless-").unwrap_or(mode).parse::<usize>()? as *mut c_void)};
 let mut target_pid=0;let mut buf=[0u16;128];
 unsafe{GetWindowThreadProcessId(target,Some(&mut target_pid));GetClassNameW(target,&mut buf);}
 let target_class=String::from_utf16_lossy(&buf).trim_end_matches('\0').to_string();
 if mode!="own" && (!unsafe{IsWindow(Some(target))}.as_bool()||!matches!(target_class.as_str(),"CASCADIA_HOSTING_WINDOW_CLASS"|"WindowsTerminalHostUI")){return Err("foreign target must be a live Windows Terminal HWND".into())}
 state.log(&format!("RECEIVER_READY ownHWND={} target={} targetPID={target_pid} targetClass={target_class} mode={mode}",window.0 as usize,target.0 as usize));
 std::fs::write(state.marker("ready"),format!("{} {}",std::process::id(),window.0 as usize))?;
 let mut child=None;let mut toast_state=None;let start=Instant::now();let mut shown_at=None;let mut observed_at=None;
 while shown_at.map_or(start.elapsed()<Duration::from_secs(90),|at:Instant|at.elapsed()<Duration::from_secs(90))&&!state.marker("stop").exists(){
  let mut msg=MSG::default();unsafe{while PeekMessageW(&mut msg,None,0,0,PM_REMOVE).as_bool(){let _=TranslateMessage(&msg);DispatchMessageW(&msg);}}
  if toast_state.is_none() && state.marker("show").exists() {
   child=Some(std::process::Command::new(std::env::current_exe()?).args(["--listen",&state.session,&std::process::id().to_string(),&state.log.lock().unwrap().to_string_lossy()]).spawn()?);
   let wait=Instant::now();while !state.marker("server-ready").exists()&&wait.elapsed()<Duration::from_secs(5){std::thread::sleep(Duration::from_millis(10))}
   if !state.marker("server-ready").exists(){return Err("server did not become ready".into())}
   let xml=XmlDocument::new()?;xml.LoadXml(&HSTRING::from(format!("<toast duration=\"long\" launch=\"open-message\"><visual><binding template=\"ToastGeneric\"><text>Ode post-return {mode} probe</text><text>Click to test COM return then receiver UI thread</text></binding></visual></toast>")))?;
   let toast=ToastNotification::CreateToastNotification(&xml)?;toast.SetTag(&HSTRING::from("postreturn"))?;toast.SetGroup(&HSTRING::from("postreturn"))?;
   let callback_state=state.clone();let handler=TypedEventHandler::new(move|_:windows::core::Ref<ToastNotification>,args:windows::core::Ref<windows::core::IInspectable>|{let arguments=args.as_ref().ok_or_else(||windows::core::Error::from_hresult(HRESULT(0x80004003u32 as i32))).and_then(|a|a.cast::<ToastActivatedEventArgs>()).and_then(|a|a.Arguments());callback_state.log(&format!("RAW_ACTIVATED arguments={arguments:?} queue_UI_thread"));callback_state.clicked.store(true,Ordering::Release);Ok(())});
   let token=toast.Activated(&handler)?;
   let notifier=ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(state.app()))?;
   notifier.Show(&toast)?;shown_at=Some(Instant::now());state.log("TOAST_SHOWN");toast_state=Some((notifier,toast,token,handler));
  }
  if state.clicked.swap(false,Ordering::AcqRel)&&!state.finished.swap(true,Ordering::AcqRel){
   let mut current_pid=0;unsafe{GetWindowThreadProcessId(target,Some(&mut current_pid));}
   if current_pid!=target_pid || !unsafe{IsWindow(Some(target))}.as_bool(){state.log("UI_TARGET_STALE");break}
   let iconic=unsafe{IsIconic(target)}.as_bool();state.log(&format!("UI_REQUEST iconic={iconic} foregroundBefore={}",unsafe{GetForegroundWindow()}.0 as usize));
   if iconic{let restored=unsafe{ShowWindow(target,SW_RESTORE)};state.log(&format!("UI_RESTORE priorVisible={} iconicAfter={}",restored.as_bool(),unsafe{IsIconic(target)}.as_bool()));}
   let requested=unsafe{SetForegroundWindow(target)}.as_bool();state.log(&format!("UI_SFW requested={requested} foregroundImmediate={}",unsafe{GetForegroundWindow()}.0 as usize));observed_at=Some(Instant::now());
  }
  if let Some(at)=observed_at {if at.elapsed()>=Duration::from_millis(100){state.log(&format!("UI_OBSERVED target={} foreground={} matches={}",target.0 as usize,unsafe{GetForegroundWindow()}.0 as usize,unsafe{GetForegroundWindow()}==target));observed_at=None;}}
  std::thread::sleep(Duration::from_millis(5));
 }
 if let Some((notifier,toast,token,_))=toast_state{let _=toast.RemoveActivated(token);let _=notifier.Hide(&toast);let _=ToastNotificationManager::History()?.RemoveGroupedTagWithId(&HSTRING::from("postreturn"),&HSTRING::from("postreturn"),&HSTRING::from(state.app()));}
 std::fs::write(state.marker("stop"),b"stop")?;
 if let Some(mut child)=child {let deadline=Instant::now();while child.try_wait()?.is_none()&&deadline.elapsed()<Duration::from_secs(2){std::thread::sleep(Duration::from_millis(20));}if child.try_wait()?.is_none(){child.kill()?;child.wait()?;}}
 if !headless {unsafe{DestroyWindow(window)}?;}state.log("RECEIVER_CLEANUP_COMPLETED");Ok(())
}
fn main(){if let Err(error)=run(){let _=std::fs::write(std::env::temp_dir().join("ode-post-return-error.txt"),error.to_string());std::process::exit(1)}}
