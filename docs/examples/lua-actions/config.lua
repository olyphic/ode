-- Merge these declarations into a declaration-style config.lua.
-- This action inserts text; sending still requires the ordinary send command.
local ode = require("ode")

ode.action("user.insert_signature", function(ctx, text)
  ctx.composer:insert(text)
end, {
  title = "Insert signature",
  description = "Insert a signature at the composer cursor",
  context = "composer",
  argument = { type = "string", default = "\n— Your name" },
})

ode.keymap("editing", function(map)
  map:bind("composer", "alt+s", "user.insert_signature")
  map:bind("composer", "alt+shift+s", "user.insert_signature", {
    argument = "\nCheers,\nYour name",
  })
end)

ode.use_keymaps("editing")
