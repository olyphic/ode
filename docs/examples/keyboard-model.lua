-- DESIGN EXAMPLE ONLY. Ode does not execute this Lua configuration yet.
-- Earlier document-builder exploration; current direction: ../planning/lua-configuration.md.
-- This builds the same document as keyboard-model.toml; nothing mutates live maps.
local keyboard = { version = 1, bind = {}, unbind = {}, block = {} }

local function bind(context, keys, action, argument, when)
  table.insert(keyboard.bind, {
    context = context,
    keys = keys,
    action = action,
    argument = argument,
    when = when,
  })
end

-- A convenience helper, not another primitive or a per-binding mode.
local function set_action_keys(context, action, keys)
  -- Transform our candidate data, including an earlier call to this helper.
  for i = #keyboard.bind, 1, -1 do
    local rule = keyboard.bind[i]
    if rule.context == context and rule.action == action then
      table.remove(keyboard.bind, i)
    end
  end
  local inherited_clear_exists = false
  for _, rule in ipairs(keyboard.unbind) do
    if rule.context == context and rule.action == action and rule.keys == nil then
      inherited_clear_exists = true
    end
  end
  if not inherited_clear_exists then
    table.insert(keyboard.unbind, { context = context, action = action })
  end
  bind(context, keys, action)
end

set_action_keys("composer", "composer.send", { "ctrl+enter" })
bind("composer", { "enter" }, "editor.newline")
bind("message", { "g 3" }, "selection.move", 3)
bind("message", { "alt+r" }, "message.send.retry", nil, {
  failed_send = true,
})
bind("message", { "alt+y", "ctrl+y" }, "message.copy")
table.insert(keyboard.block, {
  context = "message",
  keys = { "ctrl+d" },
})

return { keyboard = keyboard }
