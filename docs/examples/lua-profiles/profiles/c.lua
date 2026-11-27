local ode = require("ode")

ode.profile("c", function(profile)
  profile:label("C · Compose")
  profile:use_keymaps("shared", "a")
  profile:set("notifications.enabled", false)
end)
