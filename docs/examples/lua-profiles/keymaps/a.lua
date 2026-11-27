local ode = require("ode")

ode.keymap("a", function(map)
  map:unbind("composer", { action = "composer.send" })
  map:bind("composer", "enter", "editor.newline")
  map:bind("composer", "ctrl+enter", "composer.send")
end)
