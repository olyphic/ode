local keys = require("ode.keys")
return {
  label = "D · Direct send",
  keys = keys.compose(require("keymaps.shared"), require("keymaps.b")),
}
