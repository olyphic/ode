local keys = require("ode.keys")
return keys.compose(
  keys.unbind_action("composer", "composer.send"),
  keys.map {
    composer = {
      enter = keys.action("editor.newline"),
      ["ctrl+enter"] = keys.action("composer.send"),
    },
  }
)
