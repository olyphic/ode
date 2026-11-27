local ode = require("ode")

ode.keymap("b", function(map)
  map:unbind("composer", { action = "composer.send" })
  map:bind("composer", "ctrl+enter", "editor.newline")
  map:bind("composer", "enter", "composer.send")
end)
