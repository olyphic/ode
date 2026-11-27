-- Optional user policy. Accounts are managed in the app and stored separately.
-- Save as ~/.config/ode/config.lua, or the selected platform config directory.
-- See docs/guides/lua-configuration.md and docs/examples/lua-profiles/.
return {
  profile_defaults = {
    messaging = { default_markup = "markdown" },
  },
}
