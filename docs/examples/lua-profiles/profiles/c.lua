local keys = require("ode.keys")
return {
  label = "C · Compose",
  notifications = { enabled = false },
  keys = keys.compose(require("keymaps.shared"), require("keymaps.a")),
}
