-- Complete modular example; copy this directory's contents into the config root.
-- Accounts/rooms and remembered profile selection are application data.
local env = require("ode.environment")
return {
  default_profile = "c",
  network = {
    request_timeout = env.getenv("SSH_CONNECTION") and 180 or 120,
    sync_retry_delay_ms = 250,
    verify_tls = true,
    -- proxy = { url = "socks5://localhost:1080" },
  },
  logging = { level = "off", max_files = 7 },
  cache = {
    max_size = "400MiB", max_file_size = "20MiB",
    max_idle = "60d", cleanup_interval = "1d",
  },
  history = { window_events = 2000, cached_rooms = 8 },
  events = { show_state_events = true },
  storage = {
    -- Optional root overrides do not relocate existing accounts.
    -- data_directory = "~/.local/share/ode",
    -- cache_directory = "~/.cache/ode",
    -- downloads_directory = "~/Downloads",
    new_vault_provider = "keyring",
  },
  profile_defaults = {
    messaging = {
      default_markup = "markdown",
      typing_notices = { send = true, display = true },
      read_receipts = { send = true, display = true },
    },
    notifications = { enabled = true, via = "bell", show_message = false, name_format = "displayname" },
  },
  profiles = {
    c = require("profiles.c"),
    d = require("profiles.d"),
  },
}
