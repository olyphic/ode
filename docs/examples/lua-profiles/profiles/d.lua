local ode = require("ode")

ode.profile("d", function(profile)
  profile:label("D · Direct send")
  profile:use_keymaps("shared", "b")
end)
