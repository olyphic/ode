local ode = require("ode")

ode.keymap("shared", function(map)
  map:bind("message", "alt+y", "message.copy")
  map:bind("message", "j", "selection.next")
  map:bind("message", "k", "selection.previous")
  map:bind("message", "alt+r", "message.send.retry", {
    when = { failed_send = true },
  })
end)
