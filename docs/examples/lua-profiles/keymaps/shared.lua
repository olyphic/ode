local keys = require("ode.keys")
return keys.map {
  message = {
    ["alt+y"] = keys.action("message.copy"),
    j = keys.action("selection.move", keys.count { default = 1 }),
    ["alt+r"] = keys.when({ failed_send = true }, keys.action("message.send.retry")),
  },
}
