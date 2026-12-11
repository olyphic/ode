// Ode's foreground-permission broker. Built as a GUI-subsystem executable.
// It never opens a conversation or activates a window: the live producer does
// that from ToastNotification::Activated, after this COM callback returns.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <aclapi.h>
#include <shlobj.h>
#include <shellapi.h>
#include <notificationactivationcallback.h>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <cwchar>
#include <mutex>
#include <iterator>
#include <new>
#include <string>
#include <vector>

namespace {
constexpr CLSID kClass = {0x858d4a4b, 0x7bc7, 0x4de0,
                         {0x9d, 0x3d, 0x9f, 0x89, 0xf8, 0x78, 0xc9, 0xa3}};
constexpr wchar_t kAumid[] = L"io.github.rlcurrall.ode";
constexpr wchar_t kPrefix[] = L"ode-fg-v1:";
constexpr size_t kHeaderSize = 28;
constexpr size_t kMaximumPath = 32767;
constexpr size_t kMaximumLease = kHeaderSize + kMaximumPath * 2;

class Handle {
 public:
  explicit Handle(HANDLE value = INVALID_HANDLE_VALUE) : value_(value) {}
  ~Handle() { if (valid()) CloseHandle(value_); }
  Handle(const Handle&) = delete;
  Handle& operator=(const Handle&) = delete;
  Handle(Handle&& other) noexcept : value_(other.value_) {
    other.value_ = INVALID_HANDLE_VALUE;
  }
  bool valid() const { return value_ && value_ != INVALID_HANDLE_VALUE; }
  HANDLE get() const { return value_; }
 private:
  HANDLE value_;
};
struct LocalMemory {
  void* value = nullptr;
  ~LocalMemory() { if (value) LocalFree(value); }
};
struct ComMemory {
  PWSTR value = nullptr;
  ~ComMemory() { CoTaskMemFree(value); }
};

bool Nonce(const std::wstring& value) {
  if (value.size() != 32) return false;
  return std::all_of(value.begin(), value.end(), [](wchar_t c) {
    return (c >= L'0' && c <= L'9') || (c >= L'a' && c <= L'f');
  });
}
bool Payload(PCWSTR value, std::wstring& lease) {
  if (!value || wcsnlen_s(value, 76) != 75 ||
      std::wmemcmp(value, kPrefix, 10) != 0 || value[42] != L':') return false;
  lease.assign(value + 10, 32);
  return Nonce(lease) && Nonce(std::wstring(value + 43, 32));
}
uint32_t U32(const BYTE* value) {
  return uint32_t(value[0]) | uint32_t(value[1]) << 8 |
         uint32_t(value[2]) << 16 | uint32_t(value[3]) << 24;
}
uint64_t U64(const BYTE* value) {
  return uint64_t(U32(value)) | uint64_t(U32(value + 4)) << 32;
}
struct Lease {
  DWORD pid = 0;
  DWORD session = 0;
  uint64_t creation = 0;
  std::wstring image;
};
bool ParseLease(const std::vector<BYTE>& bytes, Lease& out) {
  if (bytes.size() < kHeaderSize ||
      std::memcmp(bytes.data(), "ODEFG001", 8) != 0) return false;
  const uint32_t units = U32(bytes.data() + 24);
  if (!units || units > kMaximumPath ||
      bytes.size() != kHeaderSize + size_t(units) * 2) return false;
  out.pid = U32(bytes.data() + 8);
  out.session = U32(bytes.data() + 12);
  out.creation = U64(bytes.data() + 16);
  if (!out.pid || !out.creation) return false;
  out.image.clear();
  out.image.reserve(units);
  for (size_t i = 0; i < units; ++i) {
    const size_t offset = kHeaderSize + i * 2;
    const wchar_t c = wchar_t(bytes[offset] | uint16_t(bytes[offset + 1]) << 8);
    if (!c) return false;
    out.image.push_back(c);
  }
  return true;
}
bool TokenSid(HANDLE process, std::vector<BYTE>& storage) {
  HANDLE raw = nullptr;
  if (!OpenProcessToken(process, TOKEN_QUERY, &raw)) return false;
  Handle token(raw);
  DWORD length = 0;
  GetTokenInformation(token.get(), TokenUser, nullptr, 0, &length);
  if (!length || length > 65536) return false;
  storage.resize(length);
  return GetTokenInformation(token.get(), TokenUser, storage.data(), length,
                             &length) != FALSE;
}
PSID Sid(std::vector<BYTE>& storage) {
  return reinterpret_cast<TOKEN_USER*>(storage.data())->User.Sid;
}
bool TrustedSid(PSID sid, PSID user) {
  return IsValidSid(sid) &&
         (EqualSid(sid, user) || IsWellKnownSid(sid, WinLocalSystemSid) ||
          IsWellKnownSid(sid, WinBuiltinAdministratorsSid));
}
// Profile anchors need not have Ode's protected DACL. Every object below the
// NotificationActivation root must have the producer's private protected DACL.
bool Security(HANDLE object, PSID user, bool requirePrivate) {
  PSID owner = nullptr;
  PACL dacl = nullptr;
  LocalMemory descriptor;
  if (GetSecurityInfo(object, SE_FILE_OBJECT,
                      OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                      &owner, nullptr, &dacl, nullptr,
                      reinterpret_cast<PSECURITY_DESCRIPTOR*>(&descriptor.value))
          != ERROR_SUCCESS || !owner || !IsValidSid(owner) ||
      !EqualSid(owner, user)) return false;
  if (!requirePrivate) return true;
  SECURITY_DESCRIPTOR_CONTROL control = 0;
  DWORD revision = 0;
  if (!GetSecurityDescriptorControl(descriptor.value, &control, &revision) ||
      !(control & SE_DACL_PRESENT) || !(control & SE_DACL_PROTECTED) ||
      !dacl || !IsValidAcl(dacl)) return false;
  for (DWORD i = 0; i < dacl->AceCount; ++i) {
    void* raw = nullptr;
    if (!GetAce(dacl, i, &raw)) return false;
    auto* header = static_cast<ACE_HEADER*>(raw);
    if (header->AceType == ACCESS_DENIED_ACE_TYPE) continue;
    if (header->AceType != ACCESS_ALLOWED_ACE_TYPE ||
        header->AceSize < sizeof(ACCESS_ALLOWED_ACE)) return false;
    auto* ace = static_cast<ACCESS_ALLOWED_ACE*>(raw);
    PSID allowed = &ace->SidStart;
    // Ensure even a malformed SID cannot make the bounds check read past ACE.
    const size_t available = header->AceSize - offsetof(ACCESS_ALLOWED_ACE, SidStart);
    if (available < 8 || *GetSidSubAuthorityCount(allowed) > 15 ||
        GetSidLengthRequired(*GetSidSubAuthorityCount(allowed)) > available ||
        !TrustedSid(allowed, user)) return false;
  }
  return true;
}
bool Kind(HANDLE object, bool directory) {
  FILE_ATTRIBUTE_TAG_INFO attributes{};
  FILE_STANDARD_INFO standard{};
  return GetFileType(object) == FILE_TYPE_DISK &&
         GetFileInformationByHandleEx(object, FileAttributeTagInfo, &attributes,
                                     sizeof(attributes)) &&
         !(attributes.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) &&
         GetFileInformationByHandleEx(object, FileStandardInfo, &standard,
                                     sizeof(standard)) &&
         bool(standard.Directory) == directory &&
         (directory || (standard.NumberOfLinks == 1 &&
                        standard.EndOfFile.QuadPart >= int64_t(kHeaderSize) &&
                        standard.EndOfFile.QuadPart <= int64_t(kMaximumLease)));
}
Handle Open(const std::wstring& path, bool directory, PSID user, bool privateAcl) {
  Handle object(CreateFileW(path.c_str(),
                           READ_CONTROL | (directory ? FILE_READ_ATTRIBUTES : GENERIC_READ),
                           FILE_SHARE_READ, nullptr, OPEN_EXISTING,
                           FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                           nullptr));
  if (!object.valid() || !Kind(object.get(), directory) ||
      !Security(object.get(), user, privateAcl)) return Handle();
  return object;
}
// Keep all opened directories and the file alive until after the grant. None
// shares delete or write access, preventing replacement while traversing.
struct LeaseHandles {
  std::vector<Handle> parents;
};
bool ReadLease(const std::wstring& nonce, PSID user, LeaseHandles& held, Lease& out) {
  if (!Nonce(nonce)) return false;
  ComMemory local;
  if (FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData, KF_FLAG_DEFAULT,
                                 nullptr, &local.value))) return false;
  std::wstring path(local.value);
  held.parents.emplace_back(Open(path, true, user, false));
  if (!held.parents.back().valid()) return false;
  const wchar_t* directories[] = {L"\\Ode", L"\\NotificationActivation", L"\\leases"};
  for (size_t i = 0; i < 3; ++i) {
    path += directories[i];
    held.parents.emplace_back(Open(path, true, user, i != 0));
    if (!held.parents.back().valid()) return false;
  }
  path += L"\\" + nonce + L".lease";
  // Handle has no move assignment, so move into a local and keep it in parents.
  held.parents.emplace_back(Open(path, false, user, true));
  HANDLE file = held.parents.back().get();
  if (!held.parents.back().valid()) return false;
  LARGE_INTEGER length{};
  if (!GetFileSizeEx(file, &length) || length.QuadPart < int64_t(kHeaderSize) ||
      length.QuadPart > int64_t(kMaximumLease)) return false;
  std::vector<BYTE> bytes(static_cast<size_t>(length.QuadPart));
  DWORD received = 0;
  if (!ReadFile(file, bytes.data(), static_cast<DWORD>(bytes.size()), &received,
                nullptr) || received != bytes.size()) return false;
  return ParseLease(bytes, out);
}
bool Validate(const std::wstring& nonce, bool grant) {
  std::vector<BYTE> currentSid;
  if (!TokenSid(GetCurrentProcess(), currentSid)) return false;
  LeaseHandles held;
  Lease lease;
  if (!ReadLease(nonce, Sid(currentSid), held, lease)) return false;
  Handle process(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,
                             FALSE, lease.pid));
  if (!process.valid()) return false;
  FILETIME creation{}, exit{}, kernel{}, user{};
  if (!GetProcessTimes(process.get(), &creation, &exit, &kernel, &user) ||
      (uint64_t(creation.dwHighDateTime) << 32 | creation.dwLowDateTime) !=
          lease.creation) return false;
  DWORD actualSession = 0, ownSession = 0;
  if (!ProcessIdToSessionId(lease.pid, &actualSession) ||
      !ProcessIdToSessionId(GetCurrentProcessId(), &ownSession) ||
      actualSession != lease.session || actualSession != ownSession) return false;
  std::vector<BYTE> processSid;
  if (!TokenSid(process.get(), processSid) ||
      !EqualSid(Sid(processSid), Sid(currentSid))) return false;
  std::wstring image(kMaximumPath + 1, L'\0');
  DWORD units = static_cast<DWORD>(image.size());
  if (!QueryFullProcessImageNameW(process.get(), 0, image.data(), &units) ||
      !units || units > kMaximumPath || units != lease.image.size() ||
      CompareStringOrdinal(image.data(), units, lease.image.data(),
                           static_cast<int>(lease.image.size()), TRUE) != CSTR_EQUAL ||
      WaitForSingleObject(process.get(), 0) != WAIT_TIMEOUT) return false;
  return !grant || AllowSetForegroundWindow(lease.pid) != FALSE;
}

using Clock = std::chrono::steady_clock;
struct Lifetime {
  std::mutex mutex;
  std::condition_variable changed;
  Clock::time_point last = Clock::now();
  std::vector<IUnknown*> objects;
  unsigned calls = 0, locks = 0;
  bool activated = false, closing = false;
} lifetime;
class Call {
 public:
  Call() {
    std::lock_guard<std::mutex> lock(lifetime.mutex);
    ++lifetime.calls;
    entered_ = !lifetime.closing;
  }
  ~Call() {
    std::lock_guard<std::mutex> lock(lifetime.mutex);
    --lifetime.calls;
    lifetime.last = Clock::now();
    lifetime.changed.notify_all();
  }
  explicit operator bool() const { return entered_; }
 private:
  bool entered_ = false;
};
class Callback final : public INotificationActivationCallback {
 public:
  Callback() {
    std::lock_guard<std::mutex> lock(lifetime.mutex);
    lifetime.objects.push_back(static_cast<INotificationActivationCallback*>(this));
  }
  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
    if (!out) return E_POINTER;
    *out = nullptr;
    if (iid != IID_IUnknown && iid != __uuidof(INotificationActivationCallback) &&
        iid != kClass) return E_NOINTERFACE;
    *out = static_cast<INotificationActivationCallback*>(this);
    AddRef();
    return S_OK;
  }
  ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }
  ULONG STDMETHODCALLTYPE Release() override {
    ULONG left;
    {
      // Remove the weak registry entry before destruction starts. Shutdown pins
      // registry entries under this same mutex, so it cannot resurrect a zero-
      // reference object whose destructor is waiting for the registry lock.
      std::lock_guard<std::mutex> lock(lifetime.mutex);
      left = --references_;
      if (!left) {
        auto* self = static_cast<INotificationActivationCallback*>(this);
        lifetime.objects.erase(std::remove(lifetime.objects.begin(),
                                           lifetime.objects.end(), self),
                               lifetime.objects.end());
        lifetime.last = Clock::now();
        lifetime.changed.notify_all();
      }
    }
    if (!left) delete this;
    return left;
  }
  HRESULT STDMETHODCALLTYPE Activate(LPCWSTR app, LPCWSTR args,
      const NOTIFICATION_USER_INPUT_DATA*, ULONG) override {
    Call call;
    if (!call) return S_OK;
    {
      std::lock_guard<std::mutex> lock(lifetime.mutex);
      lifetime.activated = true;
    }
    try {
      std::wstring nonce;
      if (app && wcsnlen_s(app, std::size(kAumid)) == std::size(kAumid) - 1 &&
          std::wcscmp(app, kAumid) == 0 && Payload(args, nonce)) {
        (void)Validate(nonce, true);
      }
    } catch (...) { /* A failed grant must not block the raw Activated event. */ }
    return S_OK;
  }
 private:
  ~Callback() = default;
  std::atomic<ULONG> references_{1};
};
class Factory final : public IClassFactory {
 public:
  HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void** out) override {
    if (!out) return E_POINTER;
    *out = nullptr;
    if (iid != IID_IUnknown && iid != IID_IClassFactory) return E_NOINTERFACE;
    *out = static_cast<IClassFactory*>(this);
    AddRef();
    return S_OK;
  }
  ULONG STDMETHODCALLTYPE AddRef() override { return ++references_; }
  ULONG STDMETHODCALLTYPE Release() override {
    const ULONG left = --references_;
    if (!left) delete this;
    return left;
  }
  HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* outer, REFIID iid,
                                            void** out) override {
    Call call;
    if (!out) return E_POINTER;
    *out = nullptr;
    if (!call) return CO_E_SERVER_STOPPING;
    if (outer) return CLASS_E_NOAGGREGATION;
    Callback* callback = nullptr;
    try { callback = new (std::nothrow) Callback(); }
    catch (...) { return E_OUTOFMEMORY; }
    if (!callback) return E_OUTOFMEMORY;
    const HRESULT result = callback->QueryInterface(iid, out);
    callback->Release();
    return result;
  }
  HRESULT STDMETHODCALLTYPE LockServer(BOOL keep) override {
    Call call;
    if (!call) return CO_E_SERVER_STOPPING;
    std::lock_guard<std::mutex> lock(lifetime.mutex);
    if (keep) ++lifetime.locks;
    else if (lifetime.locks) --lifetime.locks;
    lifetime.changed.notify_all();
    return S_OK;
  }
 private:
  std::atomic<ULONG> references_{1};
};
int Server() {
  if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) return 1;
  auto* factory = new (std::nothrow) Factory();
  DWORD cookie = 0;
  if (!factory) { CoUninitialize(); return 1; }
  const HRESULT registration = CoRegisterClassObject(kClass, factory,
      CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE | REGCLS_SUSPENDED, &cookie);
  if (FAILED(registration) || FAILED(CoResumeClassObjects())) {
    if (cookie) CoRevokeClassObject(cookie);
    factory->Release();
    CoUninitialize();
    return 1;
  }
  std::vector<IUnknown*> disconnect;
  {
    std::unique_lock<std::mutex> lock(lifetime.mutex);
    for (;;) {
      const auto idle = lifetime.activated ? std::chrono::seconds(10)
                                           : std::chrono::seconds(20);
      if (!lifetime.calls && Clock::now() - lifetime.last >= idle) {
        // Serialize the shutdown gate with CreateInstance/Activate/LockServer.
        // Retained proxies/LockServer references do not extend the idle bound.
        // Pin callbacks before disconnecting so concurrent proxy releases cannot
        // destroy an object while its identity is being disconnected.
        disconnect = lifetime.objects;
        for (auto* object : disconnect) object->AddRef();
        lifetime.closing = true;
        break;
      }
      lifetime.changed.wait_for(lock, std::chrono::milliseconds(100));
    }
  }
  CoSuspendClassObjects();
  CoRevokeClassObject(cookie);
  CoDisconnectObject(factory, 0);
  for (auto* object : disconnect) CoDisconnectObject(object, 0);
  {
    std::unique_lock<std::mutex> lock(lifetime.mutex);
    lifetime.changed.wait(lock, [] { return lifetime.calls == 0; });
  }
  for (auto* object : disconnect) object->Release();
  factory->Release();
  CoUninitialize();
  return 0;
}
bool SelfTest() {
  std::wstring nonce;
  const std::wstring zero(32, L'0'), one(32, L'1');
  const std::wstring good = std::wstring(kPrefix) + zero + L":" + one;
  if (!Payload(good.c_str(), nonce) || nonce != zero ||
      Payload((good + L"x").c_str(), nonce) ||
      Payload(good.substr(1).c_str(), nonce) || Payload(nullptr, nonce) ||
      Nonce(std::wstring(32, L'A')) || Nonce(L"..")) return false;
  auto upper = good; upper[10] = L'A';
  if (Payload(upper.c_str(), nonce)) return false;
  std::vector<BYTE> bytes(kHeaderSize + 2, 0);
  std::memcpy(bytes.data(), "ODEFG001", 8);
  bytes[8] = 1; bytes[16] = 1; bytes[24] = 1; bytes[28] = 'x';
  Lease lease;
  if (!ParseLease(bytes, lease) || lease.pid != 1 || lease.creation != 1 ||
      lease.image != L"x") return false;
  bytes.push_back(0);
  if (ParseLease(bytes, lease)) return false;
  bytes.pop_back(); bytes[28] = 0;
  return !ParseLease(bytes, lease);
}
}  // namespace

int WINAPI wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
  int count = 0;
  auto* args = CommandLineToArgvW(GetCommandLineW(), &count);
  if (!args) return 1;
  int result = 64;
  try {
    if (count == 2 && std::wcscmp(args[1], L"--self-test") == 0) {
      result = SelfTest() ? 0 : 1;
    } else if (count == 3 && std::wcscmp(args[1], L"--validate-lease") == 0) {
      // Validation never grants foreground rights and prints no private data.
      result = Validate(args[2], false) ? 0 : 1;
    } else if (count == 1 || (count == 2 &&
               (_wcsicmp(args[1], L"-Embedding") == 0 ||
                _wcsicmp(args[1], L"/Embedding") == 0 ||
                _wcsicmp(args[1], L"--Embedding") == 0))) {
      result = Server();
    }
  } catch (...) { result = 1; }
  LocalFree(args);
  return result;
}
