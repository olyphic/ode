-- Complete modular example; copy this directory's contents into the config root.
-- Accounts/rooms and remembered profile selection are application data.
local ode = require("ode")
local env = require("ode.environment")

ode.set("default_profile", "c")
ode.set("network.request_timeout", env.getenv("SSH_CONNECTION") and 180 or 120)
ode.set("network.sync_retry_delay_ms", 250)
ode.set("network.verify_tls", true)
-- ode.set("network.proxy.url", "http://localhost:8080")
-- ode.set("network.proxy.auth", "Bearer example")
-- ode.set("network.proxy.headers", {
--   ["X.Example"] = { "one", "two" },
-- })
ode.set("logging.level", "off")
ode.set("logging.max_files", 7)
ode.set("cache.max_size", "400MiB")
ode.set("cache.max_file_size", "20MiB")
ode.set("cache.max_idle", "60d")
ode.set("cache.cleanup_interval", "1d")
ode.set("history.window_events", 2000)
ode.set("history.cached_rooms", 8)
ode.set("events.show_state_events", true)
-- Optional root overrides do not relocate existing accounts.
-- ode.set("storage.data_directory", "~/.local/share/ode")
-- ode.set("storage.cache_directory", "~/.cache/ode")
-- ode.set("storage.downloads_directory", "~/Downloads")
ode.set("storage.new_vault_provider", "keyring")

-- Shared profile defaults, including the built-in Default profile.
ode.set("messaging.default_markup", "markdown")
ode.set("messaging.typing_notices.send", true)
ode.set("messaging.typing_notices.display", true)
ode.set("messaging.read_receipts.send", true)
ode.set("messaging.read_receipts.display", true)
ode.set("notifications.enabled", true)
ode.set("notifications.channels", { "bell" })
ode.set("notifications.show_message", false)
ode.set("notifications.name_format", "displayname")

require("keymaps.shared")
require("keymaps.a")
require("keymaps.b")
require("profiles.c")
require("profiles.d")
