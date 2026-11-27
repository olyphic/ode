local ode = require("ode")
local keys = require("ode.keys")

ode.keymap("shared", function(map)
  map:bind("message", "alt+y", "message.copy")
  map:bind("message", "j", "selection.move", { count = keys.count { default = 1 } })
  map:bind("message", "k", "selection.move", { count = keys.count { default = -1 } })
  map:bind("message", "alt+r", "message.send.retry", {
    when = { failed_send = true },
  })
end)
