// Disposable Windows notification activation probe. Synthetic content only.
// C# 5 / .NET Framework: builds with the compiler and WinMetadata shipped by Windows.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;
using System.Threading;
using System.Web.Script.Serialization;
using Microsoft.Win32;
using Windows.Data.Xml.Dom;
using Windows.Foundation;
using Windows.UI.Notifications;

internal static class Probe
{
    private const string OwnerVersion = "ode-winrt-probe-v1";
    private const string Group = "postreturn";
    private static readonly object LogLock = new object();
    private static string session, appId, root, shortcut, executable;
    private static ToastNotifier notifier;
    private static int counter;
    private static int callbackLogFailures;
    private static readonly Dictionary<string, Entry> Entries = new Dictionary<string, Entry>();

    private sealed class Entry
    {
        internal string Tag;
        internal ToastNotification Toast;
        internal TypedEventHandler<ToastNotification, object> Activated;
        internal TypedEventHandler<ToastNotification, ToastDismissedEventArgs> Dismissed;
        internal TypedEventHandler<ToastNotification, ToastFailedEventArgs> Failed;
        internal bool HasActivated, HasDismissed, HasFailed;
        internal int Active = 1;
        internal int Accepted;
    }

    [MTAThread]
    public static int Main(string[] args)
    {
        try
        {
            if (args.Length == 1 && args[0] == "--self-test") return SelfTest();
            if (args.Length < 3 || args[1] != "--session") throw new ArgumentException(Usage());
            Configure(args[2]);
            switch (args[0])
            {
                case "--foreground-com": RequireOwner(); RunComForeground(new IntPtr(long.Parse(args[3]))); return 0;
                case "--foreground-com-server": RequireOwner(); RunComForeground(new IntPtr(long.Parse(args[3])), false); return 0;
                case "--configure-native": RequireOwner(); ConfigureNative(args[3],args[4],args[5]); return 0;
                case "--paths": Console.WriteLine(new JavaScriptSerializer().Serialize(new { session, appId, root, shortcut, executable })); return 0;
                case "--setup": Setup(); return 0;
                case "--cleanup": RequireOwner(); Cleanup(); return 0;
                case "--history": RequireOwner(); Snapshot(); return 0;
                case "--command":
                    RequireOwner();
                    if (args.Length != 4) throw new ArgumentException(Usage());
                    QueueCommand(args[3]); return 0;
                case "--run":
                    RequireOwner();
                    int seconds = args.Length == 5 && args[3] == "--seconds" ? Int32.Parse(args[4]) : 120;
                    if (seconds < 15 || seconds > 300) throw new ArgumentException("Duration must be 15..300 seconds.");
                    Run(seconds); return 0;
                default: throw new ArgumentException(Usage());
            }
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error.ToString());
            if (root != null && Directory.Exists(root)) Log("fatal", new { type = error.GetType().FullName, error = error.Message });
            return 1;
        }
    }

    [DllImport("user32.dll")] private static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] private static extern IntPtr GetForegroundWindow();
    [DllImport("ole32.dll")] private static extern int CoRegisterClassObject(ref Guid clsid, [MarshalAs(UnmanagedType.IUnknown)] object factory, uint context, uint flags, out uint cookie);
    [DllImport("ole32.dll")] private static extern int CoRevokeClassObject(uint cookie);
    private static void RunComForeground(IntPtr host, bool show = true) {
        Guid clsid = new Guid(session);
        string keyPath = "SOFTWARE\\Classes\\CLSID\\{" + clsid + "}";
        uint cookie = 0;
        using (ManualResetEvent done = new ManualResetEvent(false)) {
            ForegroundActivation.OnActivation = delegate(string app, string arguments) {
                Log("com_callback_entered", new { app, arguments });
                if (app != appId || arguments != "open-message") return;
                bool requested = SetForegroundWindow(host);
                Log("com_foreground", new { requested, foreground = GetForegroundWindow().ToInt64(), target = host.ToInt64() });
                done.Set();
            };
            try {
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(keyPath + "\\LocalServer32")) key.SetValue("", "\"" + executable + "\" --foreground-com-server --session " + session + " " + host.ToInt64());
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(RegistryPath())) key.SetValue("CustomActivator", "{" + clsid + "}");
                object link = new ShellLink();
                try {
                    ((IPersistFile)link).Load(shortcut, 2);
                    PropertyKey property = new PropertyKey { Format = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), Id = 26 };
                    PropVariant value = new PropVariant { Type = 72, Pointer = Marshal.AllocCoTaskMem(16) };
                    Marshal.StructureToPtr(clsid, value.Pointer, false);
                    try { ((IPropertyStore)link).SetValue(ref property, ref value); ((IPropertyStore)link).Commit(); }
                    finally { PropVariantClear(ref value); }
                    ((IPersistFile)link).Save(shortcut, true);
                } finally { Marshal.FinalReleaseComObject(link); }
                SHChangeNotify(0x00000002, 0x00001005, shortcut, IntPtr.Zero);
                ForegroundFactory.ClassGuid = clsid;
                ForegroundFactory.OnCreate = delegate(Guid iid) { Log("com_factory", new { iid }); };
                Marshal.ThrowExceptionForHR(CoRegisterClassObject(ref clsid, new ForegroundFactory(), 4, 1, out cookie));
                notifier = ToastNotificationManager.CreateToastNotifier(appId);
                XmlDocument xml = new XmlDocument();
                xml.LoadXml("<toast launch=\"open-message\"><visual><binding template=\"ToastGeneric\"><text>Ode COM foreground probe</text><text>Click this disposable test notification</text></binding></visual></toast>");
                ToastNotification toast = new ToastNotification(xml); toast.Tag = "comprobe"; toast.Group = Group; toast.ExpirationTime = DateTimeOffset.UtcNow.AddSeconds(90);
                if (show) notifier.Show(toast); Log("com_shown", new { appId, clsid, show });
                done.WaitOne(90000);
                ToastNotificationManager.History.Remove(toast.Tag, toast.Group, appId); notifier.Hide(toast);
            } finally {
                if (cookie != 0) CoRevokeClassObject(cookie);
                Registry.CurrentUser.DeleteSubKeyTree(keyPath, false);
                Cleanup();
            }
        }
    }

    private static void ConfigureNative(string native, string host, string log) {
        Guid clsid=new Guid(session);string keyPath="SOFTWARE\\Classes\\CLSID\\{"+clsid+"}";
        if (RegistryKeyExists(keyPath)) throw new InvalidOperationException("CLSID already exists; refusing overwrite.");
        File.WriteAllText(Path.Combine(root, "native-clsid-owner.txt"), keyPath);
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(keyPath + "\\LocalServer32")) key.SetValue("", "\"" + native + "\" --listen " + session + " " + host + " \"" + log + "\"");
                using (RegistryKey key = Registry.CurrentUser.CreateSubKey(RegistryPath())) key.SetValue("CustomActivator", "{" + clsid + "}");
                object link = new ShellLink();
                try {
                    ((IPersistFile)link).Load(shortcut, 2);
                    PropertyKey property = new PropertyKey { Format = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), Id = 26 };
                    PropVariant value = new PropVariant { Type = 72, Pointer = Marshal.AllocCoTaskMem(16) };
                    Marshal.StructureToPtr(clsid, value.Pointer, false);
                    try { ((IPropertyStore)link).SetValue(ref property, ref value); ((IPropertyStore)link).Commit(); }
                    finally { PropVariantClear(ref value); }
                    ((IPersistFile)link).Save(shortcut, true);
                } finally { Marshal.FinalReleaseComObject(link); }
                SHChangeNotify(0x00000002, 0x00001005, shortcut, IntPtr.Zero);
        Log("native_configured",new { clsid, native, host, log });
    }
    private static string Usage()
    {
        return "--self-test | (--paths|--setup|--cleanup|--history|--run) --session HEX32 [--seconds 120] | --command --session HEX32 show-body|show-button|show-timeout|history|close|stop";
    }

    private static void Configure(string value)
    {
        if (value.Length != 32) throw new ArgumentException("Session must be 32 lowercase hex characters.");
        foreach (char c in value) if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f'))) throw new ArgumentException("Invalid session.");
        session = value;
        appId = "Ode.NotificationProbe." + session;
        root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "OdeNotificationProbe", session);
        executable = Path.GetFullPath(Assembly.GetExecutingAssembly().Location);
        shortcut = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "Ode notification probe " + session + ".lnk");
    }

    private static void RequireOwner()
    {
        string path = Path.Combine(root, "owner.txt");
        if (!File.Exists(path) || File.ReadAllText(path) != OwnerVersion + "\n" + session + "\n" + executable)
            throw new InvalidOperationException("Registration owner does not match this executable/session.");
    }

    private static void Setup()
    {
        if (Directory.Exists(root) || File.Exists(shortcut)) throw new InvalidOperationException("Session already exists; use a fresh GUID.");
        using (RegistryKey prior = Registry.CurrentUser.OpenSubKey(RegistryPath()))
            if (prior != null) throw new InvalidOperationException("AUMID already exists.");
        bool nativeSettingsExisted = RegistryKeyExists(NotificationSettingsPath());
        Directory.CreateDirectory(root);
        File.WriteAllText(Path.Combine(root, "owner.txt"), OwnerVersion + "\n" + session + "\n" + executable);
        File.WriteAllText(Path.Combine(root, "native-settings-baseline.txt"), nativeSettingsExisted ? "present" : "absent");
        Log("setup_started", new { appId, shortcut, executable, nativeSettingsExisted });
        using (RegistryKey key = Registry.CurrentUser.CreateSubKey(RegistryPath()))
        {
            key.SetValue("DisplayName", "Ode notification probe");
            key.SetValue("OdeProbeOwner", session + "\n" + executable);
        }
        object linkObject = new ShellLink();
        try
        {
            IShellLinkW link = (IShellLinkW)linkObject;
            link.SetPath(executable);
            link.SetArguments("--paths --session " + session);
            link.SetDescription("Temporary synthetic Ode notification activation probe");
            link.SetWorkingDirectory(Path.GetDirectoryName(executable));
            IPropertyStore properties = (IPropertyStore)linkObject;
            PropertyKey key = AppIdKey();
            PropVariant value = PropVariant.FromString(appId);
            try { properties.SetValue(ref key, ref value); properties.Commit(); }
            finally { PropVariantClear(ref value); }
            ((IPersistFile)linkObject).Save(shortcut, true);
        }
        finally { Marshal.FinalReleaseComObject(linkObject); }
        VerifyShortcut();
        SHChangeNotify(0x00000002, 0x00001005, shortcut, IntPtr.Zero);
        Log("setup_completed", new { appId, shortcut });
    }

    private static void VerifyShortcut()
    {
        object linkObject = new ShellLink();
        try
        {
            ((IPersistFile)linkObject).Load(shortcut, 0);
            StringBuilder target = new StringBuilder(32768);
            ((IShellLinkW)linkObject).GetPath(target, target.Capacity, IntPtr.Zero, 0);
            PropertyKey key = AppIdKey();
            PropVariant value;
            ((IPropertyStore)linkObject).GetValue(ref key, out value);
            try
            {
                if (value.Type != 31 || Marshal.PtrToStringUni(value.Pointer) != appId || !String.Equals(Path.GetFullPath(target.ToString()), executable, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidOperationException("Shortcut identity/target does not match owner.");
            }
            finally { PropVariantClear(ref value); }
        }
        finally { Marshal.FinalReleaseComObject(linkObject); }
    }

    private static string RegistryPath() { return "SOFTWARE\\Classes\\AppUserModelId\\" + appId; }
    private static string NotificationSettingsPath() { return "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings\\" + appId; }
    private static bool RegistryKeyExists(string path)
    {
        using (RegistryKey key = Registry.CurrentUser.OpenSubKey(path)) return key != null;
    }

    private static void Run(int seconds)
    {
        VerifyShortcut();
        Marshal.ThrowExceptionForHR(SetCurrentProcessExplicitAppUserModelID(appId));
        notifier = ToastNotificationManager.CreateToastNotifier(appId);
        string commands = Path.Combine(root, "command.txt");
        if (File.Exists(commands)) throw new InvalidOperationException("Stale command exists before start.");
        string lease = Path.Combine(root, "running.lock");
        using (FileStream leaseFile = new FileStream(lease, FileMode.Create, FileAccess.ReadWrite, FileShare.Read))
        {
            File.WriteAllText(Path.Combine(root, "pid.txt"), Process.GetCurrentProcess().Id.ToString());
            Stopwatch timer = Stopwatch.StartNew();
            try
            {
                Log("run_started", new { appId, pid = Process.GetCurrentProcess().Id, seconds, setting = ReadSetting() });
                Show("body", seconds);
                Log("setting_after_show", new { setting = ReadSetting() });
                bool stop = false;
                while (!stop && timer.Elapsed.TotalSeconds < seconds)
                {
                    if (Interlocked.CompareExchange(ref callbackLogFailures, 0, 0) != 0) throw new IOException("Native callback logging failed; run cannot establish complete callback evidence.");
                    if (File.Exists(commands))
                    {
                        string text = File.ReadAllText(commands);
                        if (text.Length > 512) throw new InvalidOperationException("Oversized control frame.");
                        File.Delete(commands);
                        string[] parts = text.Split('\n');
                        string action = parts[0];
                        Log("command_received", new { action });
                        switch (action)
                        {
                            case "show-body": Show("body", seconds - (int)timer.Elapsed.TotalSeconds); break;
                            case "show-button": Show("button", seconds - (int)timer.Elapsed.TotalSeconds); break;
                            case "show-timeout": Show("timeout", seconds - (int)timer.Elapsed.TotalSeconds); break;
                            case "history": Snapshot(); break;
                            case "close": RetireAll(); Snapshot(); break;
                            case "stop": stop = true; break;
                            default: throw new InvalidOperationException("Unknown command.");
                        }
                    }
                    foreach (Entry entry in new List<Entry>(Entries.Values))
                        if (Interlocked.CompareExchange(ref entry.Accepted, 0, 0) != 0 || Interlocked.CompareExchange(ref entry.Active, 0, 0) == 0) Retire(entry);
                    Thread.Sleep(50);
                }
                Log("run_stopping", new { reason = stop ? "command" : "deadline" });
            }
            finally { RetireAll(); Snapshot(); Log("run_stopped", new { entries = Entries.Count }); }
        }
    }

    private static void Show(string variant, int remainingSeconds)
    {
        if (Entries.Count >= 8 || counter >= 32) throw new InvalidOperationException("Probe notification limit reached.");
        string tag = "probe" + (++counter).ToString();
        XmlDocument xml = new XmlDocument();
        xml.LoadXml(BuildToastXml(variant, tag));
        Entry entry = new Entry { Tag = tag, Toast = new ToastNotification(xml) };
        entry.Toast.Tag = tag;
        entry.Toast.Group = Group;
        entry.Toast.ExpirationTime = DateTimeOffset.Now.AddSeconds(Math.Max(remainingSeconds, 1));
        entry.Activated = delegate(ToastNotification sender, object arguments)
        {
            string action = "";
            try { action = ((ToastActivatedEventArgs)arguments).Arguments; }
            catch (Exception error) { CallbackLog("callback_error", new { tag, error = error.Message }); return; }
            bool recognized = IsActivation(action);
            bool accepted = recognized && Interlocked.CompareExchange(ref entry.Active, 0, 0) == 1 && Interlocked.CompareExchange(ref entry.Accepted, 1, 0) == 0;
            CallbackLog("activated", new { tag, variant, action, recognized, accepted });
        };
        entry.Dismissed = delegate(ToastNotification sender, ToastDismissedEventArgs arguments)
        {
            string reason = arguments.Reason.ToString();
            // TimedOut only hides the banner: retain callback ownership for history clicks.
            if (arguments.Reason == ToastDismissalReason.UserCanceled) Interlocked.Exchange(ref entry.Active, 0);
            CallbackLog("dismissed", new { tag, reason, retainedForHistory = arguments.Reason == ToastDismissalReason.TimedOut });
        };
        entry.Failed = delegate(ToastNotification sender, ToastFailedEventArgs arguments)
        {
            Interlocked.Exchange(ref entry.Active, 0);
            CallbackLog("failed", new { tag, error = arguments.ErrorCode.ToString() });
        };
        Entries.Add(tag, entry);
        // The .NET WinRT projection retains registration tokens for these exact delegates.
        // Retain the delegates so -= revokes the corresponding native registrations.
        entry.Toast.Activated += entry.Activated;
        entry.HasActivated = true;
        entry.Toast.Dismissed += entry.Dismissed;
        entry.HasDismissed = true;
        entry.Toast.Failed += entry.Failed;
        entry.HasFailed = true;
        notifier.Show(entry.Toast);
        Log("show_submitted", new { tag, variant, appId, group = Group, lifetimeSeconds = remainingSeconds });
    }

    private static bool IsActivation(string value) { return value == "body" || value == "open-message"; }

    private static string BuildToastXml(string variant, string tag)
    {
        string description = System.Security.SecurityElement.Escape("Synthetic " + variant + " test " + tag + ": click body or Open message.");
        return "<toast launch=\"body\" duration=\"short\"><visual><binding template=\"ToastGeneric\"><text>Ode notification probe</text><text>" + description + "</text></binding></visual><audio silent=\"true\"/><actions><action content=\"Open message\" arguments=\"open-message\" activationType=\"foreground\"/></actions></toast>";
    }

    private static string ReadSetting()
    {
        try { return notifier.Setting.ToString(); }
        catch (Exception error)
        {
            Log("setting_query_failed", new { error = error.Message, hresult = error.HResult.ToString("X8") });
            return "unavailable";
        }
    }

    private static void Retire(Entry entry)
    {
        Interlocked.Exchange(ref entry.Active, 0);
        if (entry.HasActivated) { entry.Toast.Activated -= entry.Activated; entry.HasActivated = false; }
        if (entry.HasDismissed) { entry.Toast.Dismissed -= entry.Dismissed; entry.HasDismissed = false; }
        if (entry.HasFailed) { entry.Toast.Failed -= entry.Failed; entry.HasFailed = false; }
        ToastNotificationManager.History.Remove(entry.Tag, Group, appId);
        notifier.Hide(entry.Toast);
        Entries.Remove(entry.Tag);
        Log("retired", new { tag = entry.Tag });
    }

    private static void RetireAll() { foreach (Entry entry in new List<Entry>(Entries.Values)) Retire(entry); }

    private static void Snapshot()
    {
        var history = ToastNotificationManager.History.GetHistory(appId);
        List<string> tags = new List<string>();
        for (int i = 0; i < history.Count; ++i) if (history[i].Group == Group) tags.Add(history[i].Tag);
        Log("history", new { count = tags.Count, tags = tags.ToArray() });
    }

    private static void QueueCommand(string action)
    {
        if (action != "show-body" && action != "show-button" && action != "show-timeout" && action != "history" && action != "close" && action != "stop") throw new ArgumentException("Unknown command.");
        string pending = Path.Combine(root, "command.txt");
        if (File.Exists(pending)) throw new InvalidOperationException("A command is already pending.");
        string temporary = Path.Combine(root, "command-" + Guid.NewGuid().ToString("N") + ".tmp");
        File.WriteAllText(temporary, action + "\n" + Guid.NewGuid().ToString("N"));
        try { File.Move(temporary, pending); }
        finally { if (File.Exists(temporary)) File.Delete(temporary); }
        Log("command_queued", new { action });
    }

    private static void Cleanup()
    {
        string lease = Path.Combine(root, "running.lock");
        using (FileStream leaseFile = new FileStream(lease, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None))
        {
            var history = ToastNotificationManager.History.GetHistory(appId);
            for (int i = 0; i < history.Count; ++i)
                if (history[i].Group == Group) ToastNotificationManager.History.Remove(history[i].Tag, Group, appId);
            Snapshot();
            if (File.Exists(shortcut)) { VerifyShortcut(); File.Delete(shortcut); }
            using (RegistryKey key = Registry.CurrentUser.OpenSubKey(RegistryPath()))
            {
                if (key != null && (string)key.GetValue("OdeProbeOwner", "") != session + "\n" + executable) throw new InvalidOperationException("Registry ownership mismatch; refusing deletion.");
            }
            string clsidMarker = Path.Combine(root, "native-clsid-owner.txt");
            if (File.Exists(clsidMarker)) {
                string clsidPath = File.ReadAllText(clsidMarker);
                string expected = "SOFTWARE\\Classes\\CLSID\\{" + new Guid(session) + "}";
                if (clsidPath != expected) throw new InvalidOperationException("CLSID ownership marker mismatch.");
                Registry.CurrentUser.DeleteSubKeyTree(clsidPath, false);
            }
            Registry.CurrentUser.DeleteSubKeyTree(RegistryPath(), false);
            string baselinePath = Path.Combine(root, "native-settings-baseline.txt");
            string baseline = File.Exists(baselinePath) ? File.ReadAllText(baselinePath) : "unknown";
            bool nativeSettingsExisted = RegistryKeyExists(NotificationSettingsPath());
            if (baseline == "absent") Registry.CurrentUser.DeleteSubKeyTree(NotificationSettingsPath(), false);
            Log("native_settings_cleanup", new {
                baseline,
                existedAtCleanup = nativeSettingsExisted,
                removed = baseline == "absent" && nativeSettingsExisted,
                preserved = baseline != "absent" && nativeSettingsExisted,
                reason = baseline == "absent" ? "probe-created sender state" : baseline == "present" ? "preexisting sender state" : "missing or invalid baseline; conservative preservation"
            });
            string commands = Path.Combine(root, "command.txt");
            if (File.Exists(commands)) File.Delete(commands);
            File.WriteAllText(Path.Combine(root, "cleaned.txt"), DateTime.UtcNow.ToString("o"));
            Log("cleanup_completed", new { appId, shortcutAbsent = !File.Exists(shortcut), registrationAbsent = !RegistryKeyExists(RegistryPath()), nativeSettingsAbsent = !RegistryKeyExists(NotificationSettingsPath()) });
        }
    }

    private static void Log(string kind, object details)
    {
        lock (LogLock)
        {
            using (Mutex mutex = new Mutex(false, "Local\\OdeNotificationProbe.Log." + session))
            {
                bool owned = false;
                try
                {
                    try { owned = mutex.WaitOne(500); } catch (AbandonedMutexException) { owned = true; }
                    if (!owned) throw new IOException("Timed out acquiring cross-process probe log mutex.");
                    string line = new JavaScriptSerializer().Serialize(new { utc = DateTime.UtcNow.ToString("o"), kind, details });
                    if (root != null && Directory.Exists(root)) File.AppendAllText(Path.Combine(root, "events.jsonl"), line + Environment.NewLine, new UTF8Encoding(false));
                    Console.WriteLine(line);
                }
                finally { if (owned) mutex.ReleaseMutex(); }
            }
        }
    }

    private static void CallbackLog(string kind, object details)
    {
        try { Log(kind, details); }
        catch (Exception error)
        {
            Interlocked.Increment(ref callbackLogFailures);
            try { Console.Error.WriteLine("CALLBACK_LOG_FAILURE: " + error.ToString()); } catch (IOException) { }
        }
    }

    private static int SelfTest()
    {
        if (!IsActivation("body") || !IsActivation("open-message") || IsActivation("__closed") || IsActivation("unknown")) throw new Exception("Activation classification failed.");
        System.Xml.XmlDocument document = new System.Xml.XmlDocument();
        document.LoadXml(BuildToastXml("<synthetic&test>", "probe1"));
        System.Xml.XmlNodeList children = document.DocumentElement.ChildNodes;
        if (children.Count != 3 || children[0].Name != "visual" || children[1].Name != "audio" || children[2].Name != "actions") throw new Exception("Toast element order failed.");
        if (document.SelectSingleNode("/toast/actions/action/@arguments").Value != "open-message" || document.SelectSingleNode("/toast/audio/@silent").Value != "true") throw new Exception("Toast action/audio contract failed.");
        bool rejected = false;
        try { Configure("../escape"); } catch (ArgumentException) { rejected = true; }
        if (!rejected) throw new Exception("Session validation failed.");
        Console.WriteLine("{\"kind\":\"self_test\",\"passed\":true,\"os_mutations\":false}");
        return 0;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] private static extern int SetCurrentProcessExplicitAppUserModelID(string appID);
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] private static extern void SHChangeNotify(uint eventId, uint flags, [MarshalAs(UnmanagedType.LPWStr)] string path, IntPtr other);
    [DllImport("ole32.dll")] private static extern int PropVariantClear(ref PropVariant value);
    private static PropertyKey AppIdKey() { return new PropertyKey { Format = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3"), Id = 5 }; }

    [StructLayout(LayoutKind.Sequential)] private struct PropertyKey { internal Guid Format; internal uint Id; }
    [StructLayout(LayoutKind.Sequential)] private struct PropVariant
    {
        internal ushort Type, Reserved1, Reserved2, Reserved3;
        internal IntPtr Pointer, Padding;
        internal static PropVariant FromString(string value) { return new PropVariant { Type = 31, Pointer = Marshal.StringToCoTaskMemUni(value) }; }
    }
    [ComImport, Guid("00021401-0000-0000-C000-000000000046")] private class ShellLink { }
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("000214F9-0000-0000-C000-000000000046")]
    private interface IShellLinkW
    {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path, int count, IntPtr findData, uint flags);
        void GetIDList(out IntPtr list); void SetIDList(IntPtr list);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string text);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string text);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string text);
        void GetHotkey(out short key); void SetHotkey(short key);
        void GetShowCmd(out int command); void SetShowCmd(int command);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder text, int count, out int index);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string text, int index);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string path, uint reserved);
        void Resolve(IntPtr hwnd, uint flags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string path);
    }
    [ComImport, InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99")]
    private interface IPropertyStore
    {
        void GetCount(out uint count); void GetAt(uint index, out PropertyKey key);
        void GetValue(ref PropertyKey key, out PropVariant value);
        void SetValue(ref PropertyKey key, ref PropVariant value); void Commit();
    }
}

[ComVisible(true), InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("53E31837-6600-4A81-9395-75CFFE746F94")]
public interface IForegroundActivation {
 [PreserveSig] int Activate([MarshalAs(UnmanagedType.LPWStr)]string app, [MarshalAs(UnmanagedType.LPWStr)]string args, IntPtr data, uint count);
}
[ComVisible(true), ClassInterface(ClassInterfaceType.None)]
public class ForegroundActivation : IForegroundActivation {
 public static Action<string,string> OnActivation;
 public int Activate(string app,string args,IntPtr data,uint count) { try { OnActivation(app,args);return 0; } catch { return unchecked((int)0x80004005); } }
}
[ComVisible(true), InterfaceType(ComInterfaceType.InterfaceIsIUnknown), Guid("00000001-0000-0000-C000-000000000046")]
public interface IForegroundFactory {
 [PreserveSig] int CreateInstance(IntPtr outer,ref Guid iid,out IntPtr obj);
 [PreserveSig] int LockServer([MarshalAs(UnmanagedType.Bool)]bool value);
}
[ComVisible(true), ClassInterface(ClassInterfaceType.None)]
public class ForegroundFactory : IForegroundFactory {
 public static Guid ClassGuid;
 public static Action<Guid> OnCreate;
 public int CreateInstance(IntPtr outer,ref Guid iid,out IntPtr obj) {
  obj=IntPtr.Zero;if(OnCreate!=null)OnCreate(iid);if(outer!=IntPtr.Zero)return unchecked((int)0x80040110);
  if(iid==ClassGuid || iid==new Guid("00000000-0000-0000-C000-000000000046")){obj=Marshal.GetComInterfaceForObject(new ForegroundActivation(),typeof(IForegroundActivation));return 0;}
  IntPtr value=Marshal.GetIUnknownForObject(new ForegroundActivation());
  try { return Marshal.QueryInterface(value,ref iid,out obj); } finally { Marshal.Release(value); }
 }
 public int LockServer(bool value){return 0;}
}
